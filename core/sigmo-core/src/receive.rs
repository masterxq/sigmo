// SPDX-License-Identifier: AGPL-3.0-or-later
//! Receive loop and mapping of incoming content to the timeline.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use anyhow::{bail, Result};
use base64::Engine;
use futures::channel::oneshot;
use futures::future::{self, Either, LocalBoxFuture, Shared};
use futures::{FutureExt, StreamExt};
use presage::libsignal_service::content::{Content, ContentBody};
use presage::libsignal_service::prelude::ProtobufMessage;
use presage::libsignal_service::proto::{
    body_range, data_message, receipt_message, sync_message, typing_message, AttachmentPointer,
    BodyRange, DataMessage, EditMessage, StoryMessage,
};
use presage::libsignal_service::protocol::ServiceId;
use presage::model::messages::Received;
use presage::store::Thread;
use serde_json::{json, Value};
use tokio::task::AbortHandle;
use tracing::{debug, info, trace, warn};

use crate::core::Core;
use crate::ids::{self, SELF_THREAD};
use crate::timeline::{now_ms, NewMessage};

/// `DataMessage.flags`: the message changes the chat's disappearing-messages timer.
pub(crate) const FLAG_EXPIRATION_TIMER_UPDATE: u32 = 2;
/// `DataMessage.flags`: the session was reset (no visible message).
const FLAG_END_SESSION: u32 = 1;
/// `DataMessage.flags`: the message only carries the sender's profile key.
const FLAG_PROFILE_KEY_UPDATE: u32 = 4;
/// `AttachmentPointer.flags`: recorded voice message.
pub(crate) const FLAG_VOICE_MESSAGE: u32 = 1;
/// `DataMessage.ProtocolVersion.CURRENT` of the protocol definitions Sigmo is built with.
const PROTOCOL_VERSION: u32 = 8;
/// Stories are visible this long after they were posted.
pub(crate) const STORY_MS: i64 = 24 * 3600 * 1000;

/// The running receive loop of a connection.
pub struct ReceiveTask {
    /// Ends the loop while it connects or between two items.
    stop: Option<oneshot::Sender<()>>,
    /// False once the loop ended by itself (connection lost, drain connection done); it may still be closing.
    alive: Rc<Cell<bool>>,
    /// Completes when the loop task has ended.
    ended: Shared<LocalBoxFuture<'static, ()>>,
    abort: AbortHandle,
}

/// How long ending a connection waits for the loop to finish the item it is processing before aborting it.
const STOP_LIMIT: Duration = Duration::from_secs(2);

const DRAIN_FLUSH: Duration = Duration::from_secs(20);

/// Opens the receive connection. On a running connection only the mode changes; `drain` on a connection whose
/// queue is already empty reports `queue_empty` again and disconnects. Connect and disconnect take turns in the
/// order they were asked, so there is never more than one connection. Reconnecting after a loss is up to the caller.
pub async fn connect(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let drain = cmd["mode"].as_str() == Some("drain");
    let net = core.net()?;
    let _turn = core.receive_turn.lock().await;
    // Scheduled messages that came due while the system slept go out with this connection.
    crate::scheduled::release_due(core);
    if core.receiving.borrow().as_ref().is_some_and(|t| t.alive.get()) {
        core.receive_drain.set(drain);
        if drain && core.online.get() {
            let core = core.clone();
            let generation = core.receive_generation.get();
            tokio::task::spawn_local(async move {
                crate::send::finish_pending(&core, DRAIN_FLUSH).await;
                let _turn = core.receive_turn.lock().await;
                if core.receive_generation.get() != generation {
                    return;
                }
                core.emit.emit("queue_empty", json!({}));
                end(&core).await;
                core.emit.emit("connection", json!({"state": "offline"}));
            });
        } else if core.online.get() {
            core.emit.emit("connection", json!({"state": "online"}));
        }
        return Ok(json!({"already": true}));
    }
    // A loop that ended by itself may still be closing.
    end(core).await;
    core.receive_drain.set(drain);
    let generation = core.receive_generation.get();
    info!(mode = if drain { "drain" } else { "persistent" }, "connecting");
    core.emit.emit("connection", json!({"state": "connecting"}));
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let alive = Rc::new(Cell::new(true));
    let task = tokio::task::spawn_local(receive_loop(core.clone(), net, generation, stop_rx, alive.clone()));
    let abort = task.abort_handle();
    let (watcher, watched) = (core.clone(), alive.clone());
    let ended = async move {
        // A loop that ends by a panic does not report itself.
        if let Err(e) = task.await {
            if e.is_panic() {
                warn!("receive loop panicked");
                watched.set(false);
                finish(&watcher, generation, Some("internal error".to_owned()));
            }
        }
    }
    .boxed_local()
    .shared();
    tokio::task::spawn_local(ended.clone());
    *core.receiving.borrow_mut() = Some(ReceiveTask { stop: Some(stop_tx), alive, ended, abort });
    Ok(json!({}))
}

/// Sends what is pending (at most two seconds), then closes the connection. Always answers with one `offline`.
pub async fn disconnect(core: &Rc<Core>) -> Result<Value> {
    core.require_registered()?;
    let _turn = core.receive_turn.lock().await;
    if core.online.get() {
        crate::send::finish_pending(core, Duration::from_secs(2)).await;
    }
    end(core).await;
    core.emit.emit("connection", json!({"state": "offline"}));
    Ok(json!({}))
}

/// Longest wait for the server's answer to a keepalive.
const KEEPALIVE_LIMIT: Duration = Duration::from_secs(5);
/// After the answer, the receive loop counts as done with what came before once it waited for the next item this
/// long, and it gets at most `SETTLE_LIMIT` for that.
const SETTLE_QUIET_MS: i64 = 150;
const SETTLE_LIMIT: Duration = Duration::from_secs(10);

/// Proves that the connection is alive and brings the core to rest: asks the server for a keepalive (`ping`,
/// default true) and waits for the answer, then until everything that arrived before the answer is processed and
/// what is queued for sending is out. For an application that runs only for moments (a background run, before the
/// system sleeps): when this returns, it can be frozen without leaving work behind. An error means the connection
/// is gone and has to be opened again.
pub async fn keepalive(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    core.require_registered()?;
    if !core.online.get() || !core.receiving.borrow().as_ref().is_some_and(|t| t.alive.get()) {
        bail!("not_connected");
    }
    let generation = core.receive_generation.get();
    let started = now_ms();
    if cmd["ping"].as_bool().unwrap_or(true) {
        let limit = cmd["timeout_ms"].as_u64().map(Duration::from_millis).unwrap_or(KEEPALIVE_LIMIT);
        let net = core.net()?;
        match tokio::time::timeout(limit, net.keepalive()).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => bail!("not_connected: {e}"),
            Err(_) => bail!("timeout"),
        }
    }
    let rtt = now_ms() - started;
    // The answer came after everything the server sent before it; the receive loop takes these items one by one.
    let _ = tokio::time::timeout(SETTLE_LIMIT, async {
        while core.receive_busy.get() || now_ms() - core.receive_idle_since.get() < SETTLE_QUIET_MS {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    crate::send::finish_pending(core, Duration::from_secs(2)).await;
    if core.receive_generation.get() != generation {
        bail!("not_connected");
    }
    debug!(rtt_ms = rtt, ms = now_ms() - started, "keepalive");
    Ok(json!({"rtt_ms": rtt}))
}

/// Ends receiving for good (logout, shutdown): closes the connection after the commands before, without events.
pub async fn end_receiving(core: &Core) {
    let _turn = core.receive_turn.lock().await;
    end(core).await;
}

/// Tells the receive loop to end, without waiting or events; it closes its websockets when it does.
pub fn stop(core: &Core) {
    signal_stop(core);
}

fn signal_stop(core: &Core) -> Option<ReceiveTask> {
    core.receive_generation.set(core.receive_generation.get() + 1);
    core.online.set(false);
    let mut t = core.receiving.borrow_mut().take()?;
    if let Some(s) = t.stop.take() {
        let _ = s.send(());
    }
    Some(t)
}

/// Ends the receive loop and waits until its connection is closed. The loop finishes the item it is processing
/// (aborted after `STOP_LIMIT`); envelopes it has not processed stay unacknowledged and come again on the next
/// connection. Callers hold `Core::receive_turn`.
async fn end(core: &Core) {
    let Some(t) = signal_stop(core) else { return };
    if tokio::time::timeout(STOP_LIMIT, t.ended.clone()).await.is_err() {
        warn!("receive loop did not end in time, aborting");
        t.abort.abort();
        t.ended.await;
    }
    // The loop closes its websockets when it ends, but not when it panicked or was aborted.
    if let Ok(net) = core.net() {
        net.close().await;
    }
}

/// Marks the receive loop as waiting for the next item again when the item it holds is done.
struct IdleGuard<'a>(&'a Core);

impl Drop for IdleGuard<'_> {
    fn drop(&mut self) {
        self.0.receive_busy.set(false);
        self.0.receive_idle_since.set(now_ms());
    }
}

fn busy_guard(core: &Core) -> IdleGuard<'_> {
    IdleGuard(core)
}

fn current(core: &Core, generation: u64) -> bool {
    core.receive_generation.get() == generation
}

/// Minimum time between two `sync {what:"queue", state:"running"}` reports.
const QUEUE_REPORT_MS: i64 = 1000;

async fn receive_loop(
    core: Rc<Core>,
    mut net: crate::net::Net,
    generation: u64,
    stop: oneshot::Receiver<()>,
    alive: Rc<Cell<bool>>,
) {
    let stop = stop.map(|_| ()).boxed_local().shared();
    let error = {
        let connecting = net.receive(stop.clone().boxed_local());
        futures::pin_mut!(connecting);
        match future::select(connecting, stop).await {
            Either::Left((Ok(stream), _)) => receive_items(&core, generation, stream).await,
            Either::Left((Err(e), _)) => Some(e.to_string()),
            // Stopped while connecting: nothing to report, the connection is not established.
            Either::Right(_) => None,
        }
    };
    alive.set(false);
    // The websockets close with their last user, so the stream is gone by now.
    net.close().await;
    if finish(&core, generation, error) {
        let core = core.clone();
        tokio::task::spawn_local(async move { crate::account::check_authorized(&core).await });
    }
}

/// Processes what the connection delivers until it ends. Returns the error that ended it (`None` for a drain
/// connection that finished).
async fn receive_items(
    core: &Rc<Core>,
    generation: u64,
    stream: futures::stream::LocalBoxStream<'static, Received>,
) -> Option<String> {
    futures::pin_mut!(stream);
    let error = Some("connection closed".to_owned());
    if !current(core, generation) {
        return error;
    }
    let state = if core.receive_drain.get() { "draining" } else { "online" };
    info!(state, "connected");
    core.emit.emit("connection", json!({"state": state}));
    let started = now_ms();
    let (mut count, mut reported, mut queue_done) = (0usize, 0i64, false);
    core.receive_idle_since.set(now_ms());
    while let Some(item) = stream.next().await {
        // Stopped: an item not yet processed stays unacknowledged.
        if !current(core, generation) {
            break;
        }
        core.receive_busy.set(true);
        let _idle = busy_guard(core);
        if !queue_done && !matches!(item, Received::QueueEmpty) {
            count += 1;
            let now = now_ms();
            if now - reported >= QUEUE_REPORT_MS {
                reported = now;
                crate::sync::set(core, "queue", "running", Some(count), None);
            }
        }
        match item {
            Received::QueueEmpty => {
                if !queue_done {
                    queue_done = true;
                    info!(count, ms = now_ms() - started, "queue empty");
                    crate::sync::set(core, "queue", "done", Some(count), None);
                }
                core.online.set(true);
                core.emit.emit("queue_empty", json!({}));
                crate::profile::refresh_identities(core).await;
                crate::sync::on_queue_empty(core);
                core.outbox_wake.notify_one();
                if core.receive_drain.get() {
                    // Send what is queued before closing.
                    crate::send::finish_pending(core, DRAIN_FLUSH).await;
                    return None;
                }
            }
            Received::Contacts { complete, contacts } => crate::sync::contacts_received(core, complete, contacts).await,
            Received::DecryptionError(sender) => {
                warn!(sender = %sender.service_id_string(), "message could not be decrypted");
            }
            Received::Content(content) => {
                if let Err(e) = ingest(core, &content).await {
                    warn!(error = %e, "cannot store incoming content");
                }
            }
        }
    }
    error
}

/// Reports the end of the connection of `generation`. Returns whether it ended with an error (and was still the
/// current one): then the service may have stopped accepting this device, which the caller checks.
fn finish(core: &Core, generation: u64, error: Option<String>) -> bool {
    if !current(core, generation) {
        return false; // superseded by a newer connect or a disconnect
    }
    core.online.set(false);
    let mut ev = json!({"state": "offline"});
    let failed = error.is_some();
    match error {
        Some(e) => {
            info!(error = %e, "receive loop ended");
            ev["error"] = json!(e);
        }
        None => info!("disconnected"),
    }
    core.emit.emit("connection", ev);
    failed
}

fn uuid_of(id: &ServiceId) -> String {
    id.raw_uuid().to_string()
}

/// Thread of a content, following presage's rules (sync transcripts go to the destination). A destination known
/// only by its PNI is the chat of its ACI once that is known.
fn thread_of(core: &Core, content: &Content) -> Option<String> {
    let db = core.db.borrow();
    match Thread::try_from(content).ok()? {
        Thread::Group(mk) => Some(ids::group_thread(&mk)),
        Thread::Contact(sid) => {
            let mut key = ids::contact_key(&sid);
            if matches!(sid, ServiceId::Pni(_)) {
                if let Ok(Some(aci)) = db.contact_by_pni(&key) {
                    key = aci;
                }
            }
            Some(if key == db.self_aci() { SELF_THREAD.to_owned() } else { ids::contact_thread(&key) })
        }
    }
}

/// Phone number identities: `sender` proved that `pni` is theirs (PNI signature), so the chat that was started
/// on the PNI moves to the ACI; `sender` wrote to our PNI, so what we send them proves that it is ours.
fn link_phone_identities(core: &Rc<Core>, content: &Content, sender: &str, self_aci: &str) {
    let meta = &content.metadata;
    if sender == self_aci || !matches!(meta.sender, ServiceId::Aci(_)) {
        return;
    }
    if let Some(pni) = meta.pni_verified {
        let key = ids::contact_key(&ServiceId::Pni(pni));
        let known = core.db.borrow().contact_by_pni(&key).ok().flatten();
        if known.as_deref() != Some(sender) {
            match core.db.borrow().merge_pni_contact(sender, &key) {
                Ok(moved) => {
                    info!(aci = %sender, moved = moved.is_some(), "phone number identity linked to its account");
                    if let Some((from, to)) = moved {
                        core.emit.emit("thread_removed", json!({"thread": from, "merged_into": to}));
                        core.emit_thread(&to);
                    }
                    core.emit.emit("contacts_changed", json!({}));
                    crate::storage::schedule_write(core);
                }
                Err(e) => warn!(error = %e, "cannot link a phone number identity"),
            }
        }
    }
    if matches!(meta.destination, ServiceId::Pni(_)) {
        if let Err(e) = core.db.borrow().set_pni_signature_needed(sender, now_ms()) {
            warn!(error = %e, "cannot note that a contact needs our PNI signature");
        }
    }
}

/// Short description of a content for the log: its kind and, for receipts, the type and the timestamps they
/// acknowledge (no content).
fn content_kind(body: &ContentBody) -> String {
    match body {
        ContentBody::NullMessage(_) => "null".into(),
        ContentBody::DataMessage(dm) => {
            let group = if dm.group_v2.is_some() { " group" } else { "" };
            format!("data{group} ts={}", dm.timestamp.unwrap_or_default())
        }
        ContentBody::SynchronizeMessage(_) => "sync".into(),
        ContentBody::CallMessage(_) => "call".into(),
        ContentBody::ReceiptMessage(rm) => format!("receipt {:?} ts={:?}", rm.r#type(), rm.timestamp),
        ContentBody::TypingMessage(_) => "typing".into(),
        ContentBody::DecryptionErrorMessage(dem) => format!("retry request ts={}", dem.timestamp.unwrap_or_default()),
        ContentBody::StoryMessage(_) => "story".into(),
        ContentBody::EditMessage(_) => "edit".into(),
    }
}

/// Maps one decrypted content to timeline changes and events.
pub async fn ingest(core: &Rc<Core>, content: &Content) -> Result<()> {
    let meta = &content.metadata;
    let sender = uuid_of(&meta.sender);
    let self_aci = core.db.borrow().self_aci().to_owned();
    let ts_server = meta.server_timestamp.timestamp_millis();
    debug!(
        sender = %sender,
        device = %meta.sender_device,
        sealed = meta.unidentified_sender,
        kind = %content_kind(&content.body),
        ts = meta.client_timestamp.timestamp_millis(),
        "incoming"
    );
    link_phone_identities(core, content, &sender, &self_aci);
    match &content.body {
        ContentBody::DataMessage(dm) => {
            let Some(thread) = thread_of(core, content) else { return Ok(()) };
            if is_blocked(core, &thread, &sender) {
                return Ok(());
            }
            let group_timer = refresh_group(core, &thread, dm).await;
            if !from_member(core, &thread, &sender, &self_aci) && !dm.group_v2.as_ref().is_some_and(|g| g.group_change.is_some()) {
                return Ok(());
            }
            if dm.profile_key.is_some() && sender != self_aci {
                crate::profile::schedule_profile_fetch(core, &sender);
            }
            let fallback_ts = meta.client_timestamp.timestamp_millis();
            data_message(core, &thread, &sender, dm, false, ts_server, fallback_ts, group_timer).await?;
            if meta.needs_receipt {
                queue_delivery_receipt(core, &sender, dm.timestamp);
            }
        }
        ContentBody::EditMessage(em) => {
            let Some(thread) = thread_of(core, content) else { return Ok(()) };
            if is_blocked(core, &thread, &sender) {
                return Ok(());
            }
            if !from_member(core, &thread, &sender, &self_aci) {
                return Ok(());
            }
            edit_message(core, &thread, &sender, em)?;
            if meta.needs_receipt {
                queue_delivery_receipt(core, &sender, em.data_message.as_ref().and_then(|d| d.timestamp));
            }
        }
        ContentBody::SynchronizeMessage(sm) => {
            if let Some(sync_message::Content::Sent(sent)) = &sm.content {
                if let Some(thread) = thread_of(core, content) {
                    if let Some(dm) = &sent.message {
                        let group_timer = refresh_group(core, &thread, dm).await;
                        let ts = sent.timestamp.map(|t| t as i64).unwrap_or(ts_server);
                        data_message(core, &thread, &self_aci, dm, true, ts_server, ts, group_timer).await?;
                    }
                    if let Some(em) = &sent.edit_message {
                        edit_message(core, &thread, &self_aci, em)?;
                    }
                }
                // Our own stories: those to a group show in the group; those to contacts are the user's own posts
                // in "My Story", which no chat holds.
                if let Some(sm) = &sent.story_message {
                    match story_group(sm) {
                        Some(mk) => {
                            let ts = sent.timestamp.map(|t| t as i64).unwrap_or(ts_server);
                            story(core, &ids::group_thread(&mk), &self_aci, sm, true, ts, ts_server)?;
                        }
                        None => debug!("own story to contacts not shown"),
                    }
                }
            }
            match &sm.content {
                Some(sync_message::Content::Blocked(b)) => {
                    crate::profile::apply_blocked_sync(core, b);
                    crate::sync::set(core, "blocked", "done", Some(b.acis.len() + b.acis_binary.len() + b.group_ids.len()), None);
                }
                Some(sync_message::Content::Verified(v)) => crate::profile::apply_verified_sync(core, v),
                Some(sync_message::Content::ViewOnceOpen(v)) => {
                    let author = ids::aci_of(v.sender_aci.as_deref(), v.sender_aci_binary.as_deref());
                    if let (Some(author), Some(ts)) = (author, v.timestamp) {
                        view_once_viewed(core, &author, ts as i64)?;
                    }
                }
                Some(sync_message::Content::Configuration(c)) => {
                    crate::options::apply_config_sync(core, c);
                    crate::sync::set(core, "config", "done", None, None);
                }
                Some(sync_message::Content::FetchLatest(f)) => match f.r#type() {
                    sync_message::fetch_latest::Type::LocalProfile => crate::profile::refetch_profile(core, &self_aci),
                    sync_message::fetch_latest::Type::StorageManifest => crate::storage::schedule(core, false),
                    other => trace!(kind = ?other, "fetch-latest request not handled"),
                },
                Some(sync_message::Content::Request(r)) => crate::sync::answer_request(core, r.r#type()),
                Some(sync_message::Content::MessageRequestResponse(r)) => crate::deletes::apply_request_response(core, r),
                Some(sync_message::Content::DeleteForMe(d)) => crate::deletes::apply_sync(core, d),
                Some(sync_message::Content::CallEvent(e)) => {
                    crate::calls::history::remote_event(core, e, u32::from(meta.sender_device))
                }
                Some(sync_message::Content::CallLogEvent(e)) => crate::calls::history::remote_log_event(core, e),
                Some(sync_message::Content::Sent(_)) | None => {}
                Some(other) => trace!(kind = sync_kind(other), "sync message not handled"),
            }
            if !sm.read.is_empty() {
                let refs: Vec<(String, i64)> = sm
                    .read
                    .iter()
                    .filter_map(|r| {
                        Some((
                            ids::aci_of(r.sender_aci.as_deref(), r.sender_aci_binary.as_deref())?,
                            r.timestamp? as i64,
                        ))
                    })
                    .collect();
                let threads = core.db.borrow().mark_read_refs(&refs)?;
                core.expiry_wake.notify_one();
                for t in &threads {
                    core.emit_thread(t);
                    core.emit.emit("notify_clear", json!({"thread": t}));
                }
                if !threads.is_empty() {
                    core.emit_unread_total();
                }
            }
        }
        ContentBody::ReceiptMessage(rm) => {
            let status = match rm.r#type() {
                receipt_message::Type::Delivery => "delivered",
                receipt_message::Type::Read | receipt_message::Type::Viewed => "read",
            };
            // Read receipts are mutual: who does not send them does not see them.
            if status == "read" && !crate::options::current(core).read_receipts {
                return Ok(());
            }
            let ts: Vec<i64> = rm.timestamp.iter().map(|t| *t as i64).collect();
            if status == "delivered" && core.db.borrow().pni_signature_delivered(&sender, &ts)? {
                debug!(aci = %sender, "our PNI signature arrived");
            }
            let changed = core.db.borrow().apply_receipt(&sender, &ts, status, ts_server)?;
            for id in changed {
                core.emit_status(id);
            }
        }
        ContentBody::TypingMessage(tm) => {
            let thread = match &tm.group_id {
                Some(g) => format!("g:{}", hex::encode(g)),
                None => ids::contact_thread(&sender),
            };
            if is_blocked(core, &thread, &sender) || !crate::options::current(core).typing_indicators {
                return Ok(());
            }
            let started = tm.action() == typing_message::Action::Started;
            {
                let mut typing = core.typing.borrow_mut();
                let list = typing.entry(thread.clone()).or_default();
                list.retain(|a| a != &sender);
                if started {
                    list.push(sender.clone());
                } else if list.is_empty() {
                    typing.remove(&thread);
                }
            }
            core.emit.emit("typing", json!({"thread": thread, "author": sender, "started": started}));
            if started {
                expire_typing(core, thread, sender);
            }
        }
        ContentBody::CallMessage(cm) => crate::calls::on_message(core, content, cm).await,
        ContentBody::NullMessage(_) => {}
        ContentBody::StoryMessage(sm) => {
            let thread = match story_group(sm) {
                Some(mk) => ids::group_thread(&mk),
                None => ids::contact_thread(&sender),
            };
            if is_blocked(core, &thread, &sender) {
                return Ok(());
            }
            let ts = meta.client_timestamp.timestamp_millis();
            story(core, &thread, &sender, sm, false, ts, ts_server)?;
        }
        ContentBody::DecryptionErrorMessage(dem) => {
            // A device of the sender could not decrypt a message from us and asks for it again. Resending is not
            // implemented, so that device misses the message.
            warn!(
                sender = %sender,
                device = %meta.sender_device,
                failed_ts = dem.timestamp.unwrap_or_default(),
                "retry request from a device not handled"
            );
        }
    }
    Ok(())
}

/// Name of a sync message variant for the log (never its content).
fn sync_kind(c: &sync_message::Content) -> &'static str {
    use sync_message::Content as C;
    match c {
        C::Sent(_) => "sent",
        C::Contacts(_) => "contacts",
        C::Request(_) => "request",
        C::Blocked(_) => "blocked",
        C::Verified(_) => "verified",
        C::Configuration(_) => "configuration",
        C::ViewOnceOpen(_) => "view_once_open",
        C::FetchLatest(_) => "fetch_latest",
        C::Keys(_) => "keys",
        C::MessageRequestResponse(_) => "message_request_response",
        C::OutgoingPayment(_) => "outgoing_payment",
        C::PniChangeNumber(_) => "pni_change_number",
        C::CallEvent(_) => "call_event",
        C::CallLinkUpdate(_) => "call_link_update",
        C::CallLogEvent(_) => "call_log_event",
        C::DeleteForMe(_) => "delete_for_me",
        C::DeviceNameChange(_) => "device_name_change",
        C::AttachmentBackfillRequest(_) => "attachment_backfill_request",
        C::AttachmentBackfillResponse(_) => "attachment_backfill_response",
        C::UsernameChange(_) => "username_change",
    }
}

/// Content from a blocked contact, or in a blocked group, is dropped.
fn is_blocked(core: &Core, thread: &str, sender: &str) -> bool {
    let db = core.db.borrow();
    if db.contact_blocked(sender).unwrap_or(false) && !thread.starts_with("g:") {
        return true;
    }
    thread.starts_with("g:") && db.thread_blocked(thread).unwrap_or(false)
}

/// Signal clients repeat "started" while typing; without a repeat the indicator ends after 15 seconds.
fn expire_typing(core: &Rc<Core>, thread: String, author: String) {
    let key = format!("{thread}|{author}");
    let seq = {
        let mut seqs = core.typing_seq.borrow_mut();
        let n = seqs.entry(key.clone()).or_insert(0);
        *n += 1;
        *n
    };
    let core = core.clone();
    tokio::task::spawn_local(async move {
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        {
            let mut seqs = core.typing_seq.borrow_mut();
            if seqs.get(&key) != Some(&seq) {
                return;
            }
            seqs.remove(&key);
        }
        let removed = {
            let mut typing = core.typing.borrow_mut();
            let list = typing.entry(thread.clone()).or_default();
            let before = list.len();
            list.retain(|a| a != &author);
            let removed = before != list.len();
            if list.is_empty() {
                typing.remove(&thread);
            }
            removed
        };
        if removed {
            core.emit.emit("typing", json!({"thread": thread, "author": author, "started": false}));
        }
    });
}

/// Whether `sender` may post in `thread`: always in chats with a person; in a group only a full member (as the
/// group server last told us), like the Signal apps. A group change itself is checked by the group server.
fn from_member(core: &Core, thread: &str, sender: &str, self_aci: &str) -> bool {
    if sender == self_aci || !matches!(ids::parse_thread(thread), Ok(ids::ThreadRef::Group(_))) {
        return true;
    }
    match core.db.borrow().group_member(thread, sender) {
        Ok(Some(false)) => {
            info!("dropping a group message from someone who is no member");
            false
        }
        _ => true,
    }
}

fn queue_delivery_receipt(core: &Core, sender: &str, ts: Option<u64>) {
    let Some(ts) = ts else { return };
    let thread = ids::contact_thread(sender);
    let payload = json!({"author": sender, "ts": ts});
    if core.db.borrow().outbox_push("delivery", &thread, &payload, None).is_ok() {
        core.outbox_wake.notify_one();
    }
}

fn group_master_key(dm: &DataMessage) -> Option<[u8; 32]> {
    dm.group_v2.as_ref()?.master_key.as_deref()?.try_into().ok()
}

/// Mirrors the group of a message when it changed. Returns the group's new disappearing-messages timer when the
/// change set it (the group state, not the message, carries a group's timer).
async fn refresh_group(core: &Rc<Core>, thread: &str, dm: &DataMessage) -> Option<i64> {
    let mk = group_master_key(dm)?;
    if core.db.borrow().thread_join_request(thread).ok().flatten().is_some() {
        crate::group_link::answer(core, thread, &mk, dm).await;
        return None;
    }
    if !group_needs_refresh(core, thread, dm) {
        return None;
    }
    let timer = |core: &Core| core.db.borrow().expire_timer(thread).ok().map(|(t, _)| t);
    // A group seen for the first time is no change.
    let known = core.db.borrow().thread_exists(thread).unwrap_or(false);
    let before = timer(core);
    crate::groups::refresh_from_store(core, &mk).await;
    let after = timer(core);
    let is_change = dm.group_v2.as_ref().is_some_and(|g| g.group_change.is_some());
    match (before, after) {
        (Some(b), Some(a)) if a != b && known && is_change => Some(a),
        _ => None,
    }
}

fn group_needs_refresh(core: &Core, thread: &str, dm: &DataMessage) -> bool {
    let Some(ctx) = &dm.group_v2 else { return false };
    let known = core.db.borrow().thread_revision(thread).ok().flatten().unwrap_or(-1);
    ctx.group_change.is_some() || i64::from(ctx.revision.unwrap_or(0)) > known || known < 0
}

fn attachment_json(index: usize, a: &AttachmentPointer) -> Value {
    json!({
        "index": index,
        "mime": a.content_type.clone().unwrap_or_default(),
        "file": "",
        "thumb": "",
        "width": a.width.unwrap_or(0),
        "height": a.height.unwrap_or(0),
        "size": a.size.unwrap_or(0),
        "name": a.file_name.clone().unwrap_or_default(),
        "caption": a.caption.clone().unwrap_or_default(),
        "voice_note": a.flags.unwrap_or(0) & FLAG_VOICE_MESSAGE != 0,
        "state": "remote",
        "_pointer": base64::engine::general_purpose::STANDARD.encode(a.encode_to_vec()),
    })
}

/// Handles a data message (incoming, or sent by us on another device when `outgoing`).
async fn data_message(
    core: &Rc<Core>,
    thread: &str,
    author: &str,
    dm: &DataMessage,
    outgoing: bool,
    ts_server: i64,
    fallback_ts: i64,
    group_timer: Option<i64>,
) -> Result<()> {
    let ts = dm.timestamp.map(|t| t as i64).unwrap_or(fallback_ts);
    let created = core.db.borrow().ensure_thread_of(thread).unwrap_or(false);
    if action(core, thread, author, dm, outgoing, ts, ts_server)? {
        if created {
            core.emit_thread(thread);
        }
        return Ok(());
    }

    let flags = dm.flags.unwrap_or(0);
    let mut msg = NewMessage {
        thread: thread.to_owned(),
        author: author.to_owned(),
        outgoing,
        ts,
        ts_server,
        status: if outgoing { "sent" } else { "received" }.to_owned(),
        body: dm.body.clone().unwrap_or_default(),
        kind: "text".into(),
        expires_in: i64::from(dm.expire_timer.unwrap_or(0)),
        ranges: ranges_json(&dm.body_ranges),
        ..Default::default()
    };
    let explicit_timer = flags & FLAG_EXPIRATION_TIMER_UPDATE != 0;
    let is_group_change = dm.group_v2.as_ref().is_some_and(|g| g.group_change.is_some());
    let extra = extra_json(dm, outgoing);
    if let Some(question) = extra["poll"]["question"].as_str() {
        // The question is the message's text: chat list, quotes and search see it.
        msg.body = question.to_owned();
    }
    let has_content =
        !msg.body.is_empty() || !dm.attachments.is_empty() || dm.sticker.is_some() || !extra.as_object().is_some_and(|o| o.is_empty());
    // One-to-one chats: every message carries the chat's timer. Groups keep it in the group state.
    let timer_update = if dm.group_v2.is_none() {
        let secs = i64::from(dm.expire_timer.unwrap_or(0));
        let version = i64::from(dm.expire_timer_version.unwrap_or(0));
        let (accepted, changed) = core.db.borrow().apply_expire_timer(thread, secs, version, explicit_timer)?;
        if accepted && changed && !explicit_timer {
            // A timer that changed with an ordinary message: note it before the message.
            system_entry(core, thread, author, outgoing, ts - 1, ts_server, &format!("expire_timer:{secs}"));
        }
        (accepted && explicit_timer).then_some(secs)
    } else {
        group_timer.filter(|_| is_group_change && !has_content)
    };
    if let Some(secs) = timer_update {
        msg.kind = "system".into();
        msg.body = format!("expire_timer:{secs}");
        msg.expires_in = 0;
        msg.ranges.clear();
        msg.read = true;
    } else if explicit_timer && dm.group_v2.is_none() {
        // A stale timer update (older version than the known one).
        if created {
            core.emit_thread(thread);
        }
        return Ok(());
    } else if is_group_change && !has_content {
        msg.kind = "system".into();
        msg.body = "group_update".into();
        msg.read = true;
    } else if !has_content {
        // Nothing to show: profile key updates, session resets, group messages that only move the revision. Content
        // of a newer protocol (a sender marks it with the version it needs) is shown as a hint instead.
        let version = dm.required_protocol_version.unwrap_or(0);
        if version > PROTOCOL_VERSION && flags & (FLAG_PROFILE_KEY_UPDATE | FLAG_END_SESSION) == 0 {
            debug!(thread = %thread, version, "message of a newer protocol version");
            system_entry(core, thread, author, outgoing, ts, ts_server, "unsupported");
        } else if created {
            core.emit_thread(thread);
        }
        return Ok(());
    }
    if msg.kind == "text" && extra.as_object().is_some_and(|o| !o.is_empty()) {
        msg.extra = extra;
    }
    if let Some(q) = &dm.quote {
        if let (Some(qa), Some(qid)) = (ids::aci_of(q.author_aci.as_deref(), q.author_aci_binary.as_deref()), q.id) {
            msg.quote = Some((qa, qid as i64, q.text.clone().unwrap_or_default()));
            msg.quote_ranges = ranges_json(&q.body_ranges);
        }
    }
    // Sent view-once media cannot be opened by its sender, also not on another own device.
    let viewed = msg.extra["view_once"]["viewed"].as_bool() == Some(true);
    if !viewed {
        msg.attachments = dm.attachments.iter().enumerate().map(|(i, a)| attachment_json(i, a)).collect();
    }
    if let Some(s) = &dm.sticker {
        if let Some(data) = &s.data {
            let mut a = attachment_json(msg.attachments.len(), data);
            a["sticker"] = json!(true);
            a["emoji"] = json!(s.emoji.clone().unwrap_or_default());
            if let (Some(pack), Some(key), Some(id)) = (&s.pack_id, &s.pack_key, s.sticker_id) {
                a["pack_id"] = json!(hex::encode(pack));
                a["sticker_id"] = json!(id);
                a["_pack_key"] = json!(hex::encode(key));
            }
            msg.attachments.push(a);
        }
    }

    let id = core.db.borrow().insert_message(&msg)?;
    let Some(id) = id else { return Ok(()) };
    if msg.expires_in > 0 && (outgoing || msg.read) {
        core.expiry_wake.notify_one();
    }
    core.emit_message(id, true);
    core.emit_thread(thread);
    if !outgoing && msg.kind == "text" {
        core.emit_unread_total();
        notify(core, thread, id, author, &msg);
    }
    crate::attachments::auto_download(core, id);
    Ok(())
}

/// Applies a data message that acts on other messages or the chat (deletion, reaction, poll vote, ...) instead of
/// being one. Returns whether `dm` was such an action.
fn action(core: &Rc<Core>, thread: &str, author: &str, dm: &DataMessage, outgoing: bool, ts: i64, ts_server: i64) -> Result<bool> {
    if let Some(data_message::Delete { target_sent_timestamp: Some(t) }) = &dm.delete {
        let id = core.db.borrow().apply_remote_delete(author, *t as i64)?;
        if let Some(id) = id {
            core.emit_message(id, false);
            core.emit_thread(thread);
            core.emit_unread_total();
        }
        return Ok(true);
    }
    if let Some(d) = &dm.admin_delete {
        // A group admin deletes someone's message for everyone.
        let target = ids::aci_of(None, d.target_author_aci_binary.as_deref());
        let admin = core.db.borrow().group_admin(thread, author).unwrap_or(false);
        match (target, d.target_sent_timestamp) {
            (Some(target), Some(t)) if admin => {
                let id = core.db.borrow().apply_remote_delete(&target, t as i64)?;
                if let Some(id) = id {
                    core.emit_message(id, false);
                    core.emit_thread(thread);
                    core.emit_unread_total();
                }
            }
            _ => debug!(thread = %thread, "deletion by someone who is no admin ignored"),
        }
        return Ok(true);
    }
    if let Some(r) = &dm.reaction {
        let target = ids::aci_of(r.target_author_aci.as_deref(), r.target_author_aci_binary.as_deref());
        if let (Some(target), Some(target_ts)) = (target, r.target_sent_timestamp) {
            let emoji = r.emoji.as_deref().unwrap_or_default();
            let remove = r.remove.unwrap_or(false);
            let id = core.db.borrow().apply_reaction(&target, target_ts as i64, author, emoji, remove, ts)?;
            match id {
                Some(id) => core.emit_message(id, false),
                // A reaction to a story that is not (or no longer) here: shown as a reply to the story.
                None if dm.story_context.is_some() && !remove && !emoji.is_empty() => return Ok(false),
                None => {}
            }
        }
        return Ok(true);
    }
    if let Some(v) = &dm.poll_vote {
        let target = ids::aci_of(None, v.target_author_aci_binary.as_deref());
        if let (Some(target), Some(t)) = (target, v.target_sent_timestamp) {
            let count = i64::from(v.vote_count.unwrap_or(0));
            let id = core.db.borrow().apply_poll_vote(&target, t as i64, author, &v.option_indexes, count)?;
            if let Some(id) = id {
                core.emit_message(id, false);
            }
        }
        return Ok(true);
    }
    if let Some(p) = &dm.poll_terminate {
        if let Some(t) = p.target_sent_timestamp {
            let ended = core.db.borrow().end_poll(author, t as i64)?;
            if let Some((id, question)) = ended {
                core.emit_message(id, false);
                let question: String = question.chars().filter(|c| *c != '\n').take(100).collect();
                system_entry(core, thread, author, outgoing, ts, ts_server, &format!("poll_ended:{question}"));
            }
        }
        return Ok(true);
    }
    if let Some(update) = &dm.group_call_update {
        // A member joined or left a group call: one call message per call (Desktop), and a fresh look at the call.
        crate::calls::group::update_message(core, thread, author, ts, update.era_id.as_deref());
        return Ok(true);
    }
    let note = if dm.pin_message.is_some() {
        "message_pinned"
    } else if dm.unpin_message.is_some() {
        "message_unpinned"
    } else if dm.payment.is_some() {
        "payment"
    } else if dm.gift_badge.is_some() {
        "gift_badge"
    } else {
        return Ok(false);
    };
    // Content Sigmo has no view for: a line in the chat says what came.
    system_entry(core, thread, author, outgoing, ts, ts_server, note);
    Ok(true)
}

/// Content of a data message beyond text and files (`NewMessage::extra`), as an object (empty for none).
fn extra_json(dm: &DataMessage, outgoing: bool) -> Value {
    let mut extra = json!({});
    if let Some(p) = &dm.poll_create {
        extra["poll"] = json!({
            "question": p.question.clone().unwrap_or_default(),
            "multiple": p.allow_multiple.unwrap_or(false),
            "options": p.options,
        });
    }
    if dm.is_view_once == Some(true) && (!dm.attachments.is_empty() || outgoing) {
        let mime = dm.attachments.first().and_then(|a| a.content_type.clone()).unwrap_or_default();
        extra["view_once"] = json!({"viewed": outgoing, "mime": mime});
    }
    if !dm.contact.is_empty() {
        extra["contacts"] = Value::Array(dm.contact.iter().map(shared_contact).collect());
    }
    if let Some(c) = &dm.story_context {
        if let (Some(a), Some(t)) = (ids::aci_of(c.author_aci.as_deref(), c.author_aci_binary.as_deref()), c.sent_timestamp) {
            let mut reply = json!({"author": a, "ts": t});
            if let Some(r) = dm.reaction.as_ref().and_then(|r| r.emoji.clone()) {
                reply["reaction"] = json!(r);
            }
            extra["story_reply"] = reply;
        }
    }
    extra
}

/// A shared contact card: name, numbers, e-mail addresses, organization.
fn shared_contact(c: &data_message::Contact) -> Value {
    let name = c.name.as_ref().map_or_else(String::new, |n| {
        if let Some(nick) = n.nickname.as_deref().filter(|s| !s.is_empty()) {
            return nick.to_owned();
        }
        [&n.prefix, &n.given_name, &n.middle_name, &n.family_name, &n.suffix]
            .into_iter()
            .filter_map(|p| p.as_deref().filter(|s| !s.is_empty()))
            .collect::<Vec<_>>()
            .join(" ")
    });
    let organization = c.organization.clone().unwrap_or_default();
    json!({
        "name": if name.is_empty() { organization.clone() } else { name },
        "organization": organization,
        "numbers": c.number.iter().filter_map(|p| p.value.clone()).collect::<Vec<_>>(),
        "emails": c.email.iter().filter_map(|e| e.value.clone()).collect::<Vec<_>>(),
    })
}

/// Signal body ranges as stored: `{start, length, aci}` for mentions, `{start, length, style}` for text styles.
pub(crate) fn ranges_json(ranges: &[BodyRange]) -> Vec<Value> {
    use body_range::{AssociatedValue, Style};
    ranges
        .iter()
        .filter_map(|r| {
            let mut v = json!({"start": r.start?, "length": r.length?});
            match r.associated_value.as_ref()? {
                AssociatedValue::MentionAci(s) => v["aci"] = json!(ids::aci_of(Some(s), None)?),
                AssociatedValue::MentionAciBinary(b) => v["aci"] = json!(ids::aci_of(None, Some(b))?),
                AssociatedValue::Style(s) => {
                    v["style"] = json!(match Style::try_from(*s).ok()? {
                        Style::Bold => "bold",
                        Style::Italic => "italic",
                        Style::Spoiler => "spoiler",
                        Style::Strikethrough => "strikethrough",
                        Style::Monospace => "monospace",
                        Style::None => return None,
                    })
                }
            }
            Some(v)
        })
        .collect()
}

/// The group a story was posted to, if any.
fn story_group(sm: &StoryMessage) -> Option<[u8; 32]> {
    sm.group.as_ref()?.master_key.as_deref()?.try_into().ok()
}

/// A story shows in the chat of its author (or its group) until it expires, 24 hours after it was posted. It is
/// no unread message and no notification, and does not move the chat up.
fn story(core: &Rc<Core>, thread: &str, author: &str, sm: &StoryMessage, outgoing: bool, ts: i64, ts_server: i64) -> Result<()> {
    use presage::libsignal_service::proto::{story_message::Attachment, text_attachment};
    let posted = if ts_server > 0 { ts_server } else { ts };
    if now_ms() - posted >= STORY_MS {
        trace!("expired story");
        return Ok(());
    }
    if thread.starts_with("g:") && !core.db.borrow().thread_exists(thread)? {
        debug!("story of an unknown group");
        return Ok(());
    }
    let created = core.db.borrow().ensure_thread_of(thread).unwrap_or(false);
    let hex = |c: u32| format!("#{:06x}", c & 0x00ff_ffff);
    let mut story = json!({"replies": sm.allows_replies.unwrap_or(false)});
    let mut msg = NewMessage {
        thread: thread.to_owned(),
        author: author.to_owned(),
        outgoing,
        ts,
        ts_server,
        status: if outgoing { "sent" } else { "received" }.to_owned(),
        kind: "story".into(),
        expires_in: STORY_MS / 1000,
        read: true,
        ranges: ranges_json(&sm.body_ranges),
        ..Default::default()
    };
    match &sm.attachment {
        Some(Attachment::FileAttachment(a)) => {
            msg.body = a.caption.clone().unwrap_or_default();
            msg.attachments = vec![attachment_json(0, a)];
        }
        Some(Attachment::TextAttachment(t)) => {
            msg.body = t.text.clone().unwrap_or_default();
            let background = match &t.background {
                Some(text_attachment::Background::Color(c)) => Some(*c),
                Some(text_attachment::Background::Gradient(g)) => g.colors.first().copied().or(g.start_color),
                None => None,
            };
            if let Some(c) = background {
                story["background"] = json!(hex(c));
            }
            if let Some(c) = t.text_foreground_color {
                story["foreground"] = json!(hex(c));
            }
            if let Some(url) = t.preview.as_ref().and_then(|p| p.url.clone()) {
                story["url"] = json!(url);
            }
        }
        None => {}
    }
    msg.extra = json!({"story": story});
    let id = core.db.borrow().insert_message(&msg)?;
    match id {
        Some(id) => {
            core.expiry_wake.notify_one();
            core.emit_message(id, true);
            core.emit_thread(thread);
            crate::attachments::auto_download(core, id);
        }
        None if created => core.emit_thread(thread),
        None => {}
    }
    Ok(())
}

/// View-once media was opened (here or on another own device): its files go away.
pub(crate) fn view_once_viewed(core: &Core, author: &str, ts: i64) -> Result<Option<i64>> {
    let id = core.db.borrow().view_once_viewed(author, ts)?;
    if let Some(id) = id {
        core.emit_message(id, false);
        if let Some(thread) = core.db.borrow().message_thread(id)? {
            core.emit_thread(&thread);
        }
        core.emit_unread_total();
    }
    Ok(id)
}

/// Stores a system entry (`body` = code) of `author` and emits it.
pub(crate) fn system_entry(core: &Core, thread: &str, author: &str, outgoing: bool, ts: i64, ts_server: i64, body: &str) {
    let msg = NewMessage {
        thread: thread.to_owned(),
        author: author.to_owned(),
        outgoing,
        ts,
        ts_server,
        status: if outgoing { "sent" } else { "received" }.to_owned(),
        body: body.to_owned(),
        kind: "system".into(),
        read: true,
        ..Default::default()
    };
    let id = core.db.borrow().insert_message(&msg);
    match id {
        Ok(Some(id)) => {
            core.emit_message(id, true);
            core.emit_thread(thread);
        }
        Ok(None) => {}
        Err(e) => warn!(error = %e, "cannot store system entry"),
    }
}

fn edit_message(core: &Rc<Core>, thread: &str, author: &str, em: &EditMessage) -> Result<()> {
    let (Some(target), Some(dm)) = (em.target_sent_timestamp, &em.data_message) else { return Ok(()) };
    let edit_ts = dm.timestamp.map(|t| t as i64).unwrap_or_else(now_ms);
    let ranges = ranges_json(&dm.body_ranges);
    let id = core
        .db
        .borrow()
        .apply_edit(author, target as i64, dm.body.as_deref().unwrap_or_default(), &ranges, edit_ts)?;
    if let Some(id) = id {
        core.emit_message(id, false);
        core.emit_thread(thread);
    }
    Ok(())
}

/// Emits "notify" for a new, unread, unmuted message from someone else.
fn notify(core: &Core, thread: &str, id: i64, author: &str, msg: &NewMessage) {
    if crate::storage::state_unknown(core) {
        debug!(%thread, "no notification before the chat state is known");
        return;
    }
    let db = core.db.borrow();
    if author == db.self_aci() {
        return;
    }
    // A muted chat stays quiet, except for a mention of the user where the chat's setting allows it (Signal:
    // mentions notify in muted groups unless "dontNotifyForMentionsIfMuted").
    if db.thread_muted(thread, now_ms()).unwrap_or(false) {
        let mentions_me = msg.ranges.iter().any(|r| r["aci"].as_str() == Some(db.self_aci()));
        if !mentions_me || !crate::storage::mentions_notify_when_muted(&db, thread) {
            return;
        }
        debug!(%thread, "notification for a mention in a muted chat");
    }
    let t = db.thread_json(thread).ok().flatten().unwrap_or(Value::Null);
    let sender_name = db.display_name(author).unwrap_or_default();
    let attachments = Value::Array(msg.attachments.clone()).to_string();
    let body = if msg.body.is_empty() {
        crate::timeline::snippet_of("", &attachments, &msg.extra)
    } else {
        msg.body.clone()
    };
    let mentions: Vec<&Value> = msg.ranges.iter().filter(|r| r["aci"].is_string()).collect();
    core.emit.emit(
        "notify",
        json!({
            "thread": thread,
            "message_id": id,
            "title": t["title"],
            "body": body,
            "mentions": mentions,
            "kind": crate::timeline::content_kind(&msg.kind, &attachments, &msg.extra),
            "author": author,
            "sender_name": sender_name,
            "avatar": t["avatar"],
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use presage::libsignal_service::proto::{DecryptionErrorMessage, ReceiptMessage};

    #[test]
    fn content_kind_names_receipts_and_retry_requests() {
        let receipt = ReceiptMessage { r#type: Some(receipt_message::Type::Delivery as i32), timestamp: vec![5, 7] };
        assert_eq!(content_kind(&ContentBody::ReceiptMessage(receipt)), "receipt Delivery ts=[5, 7]");
        let retry = DecryptionErrorMessage { timestamp: Some(9), ..Default::default() };
        assert_eq!(content_kind(&ContentBody::DecryptionErrorMessage(retry)), "retry request ts=9");
        let data = DataMessage { timestamp: Some(3), ..Default::default() };
        assert_eq!(content_kind(&ContentBody::DataMessage(data)), "data ts=3");
    }
}

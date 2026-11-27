// SPDX-License-Identifier: AGPL-3.0-or-later
//! Receive loop and mapping of incoming content to the timeline.

use std::rc::Rc;

use anyhow::{bail, Result};
use base64::Engine;
use futures::channel::oneshot;
use futures::{FutureExt, StreamExt};
use presage::libsignal_service::content::{Content, ContentBody};
use presage::libsignal_service::prelude::ProtobufMessage;
use presage::libsignal_service::proto::{
    call_message, data_message, receipt_message, sync_message, typing_message, AttachmentPointer, DataMessage,
    EditMessage,
};
use presage::libsignal_service::protocol::ServiceId;
use presage::manager::Registered;
use presage::model::messages::Received;
use presage::store::Thread;
use presage::Manager;
use presage_store_sqlite::SqliteStore;
use serde_json::{json, Value};
use tokio::task::AbortHandle;
use tracing::{info, trace, warn};

use crate::core::Core;
use crate::ids::{self, SELF_THREAD};
use crate::timeline::{now_ms, NewMessage};

/// `DataMessage.flags`: the message changes the chat's disappearing-messages timer.
pub(crate) const FLAG_EXPIRATION_TIMER_UPDATE: u32 = 2;
/// `AttachmentPointer.flags`: recorded voice message.
pub(crate) const FLAG_VOICE_MESSAGE: u32 = 1;

/// The running receive loop of a connection.
pub struct ReceiveTask {
    /// Ends the loop between two items (dropping it does too).
    stop: Option<oneshot::Sender<()>>,
    abort: AbortHandle,
}

/// Opens the receive connection. On a running connection only the mode changes; `drain` on a connection whose
/// queue is already empty reports `queue_empty` again and disconnects. Reconnecting after a loss is up to the caller.
pub fn connect(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let drain = cmd["mode"].as_str() == Some("drain");
    let manager = core.manager()?;
    if core.receiving.borrow().is_some() {
        core.receive_drain.set(drain);
        if drain && core.online.get() {
            let core = core.clone();
            let generation = core.receive_generation.get();
            tokio::task::spawn_local(async move {
                crate::send::finish_pending(&core, DRAIN_FLUSH).await;
                if core.receive_generation.get() != generation {
                    return;
                }
                core.emit.emit("queue_empty", json!({}));
                stop(&core);
                core.emit.emit("connection", json!({"state": "offline"}));
            });
        } else if core.online.get() {
            core.emit.emit("connection", json!({"state": "online"}));
        }
        return Ok(json!({"already": true}));
    }
    stop(core);
    core.receive_drain.set(drain);
    let generation = core.receive_generation.get();
    info!(mode = if drain { "drain" } else { "persistent" }, "connecting");
    core.emit.emit("connection", json!({"state": "connecting"}));
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let task = tokio::task::spawn_local(receive_loop(core.clone(), manager, generation, stop_rx));
    *core.receiving.borrow_mut() = Some(ReceiveTask { stop: Some(stop_tx), abort: task.abort_handle() });
    // A loop that ends by a panic does not report itself.
    let watcher = core.clone();
    tokio::task::spawn_local(async move {
        if let Err(e) = task.await {
            if e.is_panic() {
                warn!("receive loop panicked");
                finish(&watcher, generation, Some("internal error".to_owned()));
            }
        }
        watcher.receive_ended.notify_waiters();
    });
    Ok(json!({}))
}

/// Sends what is pending (at most two seconds), then closes the connection.
pub async fn disconnect(core: &Rc<Core>) -> Result<Value> {
    if core.manager.borrow().is_none() {
        bail!("not_registered");
    }
    let generation = core.receive_generation.get();
    if core.online.get() {
        crate::send::finish_pending(core, std::time::Duration::from_secs(2)).await;
    }
    // A newer connect while the queue was flushed owns the connection now.
    if core.receive_generation.get() == generation {
        stop(core);
        core.emit.emit("connection", json!({"state": "offline"}));
    }
    Ok(json!({"generation_changed": core.receive_generation.get() != generation}))
}

const DRAIN_FLUSH: std::time::Duration = std::time::Duration::from_secs(20);

/// Ends the receive loop without emitting events. The loop finishes the item it is processing; envelopes it
/// has not processed stay unacknowledged and come again on the next connection.
pub fn stop(core: &Core) {
    if let Some(mut t) = core.receiving.borrow_mut().take() {
        if let Some(s) = t.stop.take() {
            let _ = s.send(());
        }
    }
    core.receive_generation.set(core.receive_generation.get() + 1);
    core.online.set(false);
}

/// Stops receiving and waits up to `limit` for the loop to end; aborts it after that.
pub async fn stop_and_wait(core: &Core, limit: std::time::Duration) {
    let Some(mut t) = core.receiving.borrow_mut().take() else {
        stop(core);
        return;
    };
    if let Some(s) = t.stop.take() {
        let _ = s.send(());
    }
    stop(core);
    if !t.abort.is_finished() && tokio::time::timeout(limit, core.receive_ended.notified()).await.is_err() {
        warn!("receive loop did not end in time, aborting");
        t.abort.abort();
    }
}

/// Minimum time between two `sync {what:"queue", state:"running"}` reports.
const QUEUE_REPORT_MS: i64 = 1000;

async fn receive_loop(
    core: Rc<Core>,
    mut manager: Manager<SqliteStore, Registered>,
    generation: u64,
    stop: oneshot::Receiver<()>,
) {
    let stream = match manager.receive_messages_until(stop.map(|_| ())).await {
        Ok(s) => s,
        Err(e) => {
            finish(&core, generation, Some(e.to_string()));
            return;
        }
    };
    futures::pin_mut!(stream);
    let state = if core.receive_drain.get() { "draining" } else { "online" };
    info!(state, "connected");
    core.emit.emit("connection", json!({"state": state}));
    let started = now_ms();
    let (mut count, mut reported, mut queue_done) = (0usize, 0i64, false);
    let mut error = Some("connection closed".to_owned());
    while let Some(item) = stream.next().await {
        if !queue_done && !matches!(item, Received::QueueEmpty) {
            count += 1;
            let now = now_ms();
            if now - reported >= QUEUE_REPORT_MS {
                reported = now;
                crate::sync::set(&core, "queue", "running", Some(count), None);
            }
        }
        match item {
            Received::QueueEmpty => {
                if !queue_done {
                    queue_done = true;
                    info!(count, ms = now_ms() - started, "queue empty");
                    crate::sync::set(&core, "queue", "done", Some(count), None);
                }
                core.online.set(true);
                core.emit.emit("queue_empty", json!({}));
                crate::profile::refresh_identities(&core).await;
                crate::sync::on_queue_empty(&core);
                core.outbox_wake.notify_one();
                if core.receive_drain.get() {
                    // Send what is queued before closing.
                    crate::send::finish_pending(&core, DRAIN_FLUSH).await;
                    error = None;
                    break;
                }
            }
            Received::Contacts { complete, contacts } => crate::sync::contacts_received(&core, complete, contacts).await,
            Received::DecryptionError(sender) => {
                warn!(sender = %sender.service_id_string(), "message could not be decrypted");
            }
            Received::Content(content) => {
                if let Err(e) = ingest(&core, &content).await {
                    warn!(error = %e, "cannot store incoming content");
                }
            }
        }
    }
    finish(&core, generation, error);
}

fn finish(core: &Core, generation: u64, error: Option<String>) {
    if core.receive_generation.get() != generation {
        return; // superseded by a newer connect or a disconnect
    }
    core.receiving.borrow_mut().take();
    core.online.set(false);
    let mut ev = json!({"state": "offline"});
    match error {
        Some(e) => {
            info!(error = %e, "receive loop ended");
            ev["error"] = json!(e);
        }
        None => info!("disconnected"),
    }
    core.emit.emit("connection", ev);
}

fn uuid_of(id: &ServiceId) -> String {
    id.raw_uuid().to_string()
}

/// Thread of a content, following presage's rules (sync transcripts go to the destination).
fn thread_of(core: &Core, content: &Content) -> Option<String> {
    let self_aci = core.db.borrow().self_aci().to_owned();
    match Thread::try_from(content).ok()? {
        Thread::Group(mk) => Some(ids::group_thread(&mk)),
        Thread::Contact(sid) => {
            let u = uuid_of(&sid);
            Some(if u == self_aci { SELF_THREAD.to_owned() } else { ids::contact_thread(&u) })
        }
    }
}

/// Makes sure a thread exists; contact threads get the contact's display name.
fn ensure_thread(core: &Core, thread: &str) -> bool {
    let db = core.db.borrow();
    let created = match ids::parse_thread(thread) {
        Ok(ids::ThreadRef::Contact(u)) => {
            let created = db.ensure_thread(thread, "contact", &db.display_name(&u.to_string()).unwrap_or_default());
            let _ = db.refresh_contact_thread_title(&u.to_string());
            created
        }
        Ok(ids::ThreadRef::Group(_)) => db.ensure_thread(thread, "group", ""),
        Ok(ids::ThreadRef::SelfNote) => db.ensure_thread(thread, "self", ""),
        Err(_) => Ok(false),
    };
    created.unwrap_or(false)
}

/// Maps one decrypted content to timeline changes and events.
pub async fn ingest(core: &Rc<Core>, content: &Content) -> Result<()> {
    let meta = &content.metadata;
    let sender = uuid_of(&meta.sender);
    let self_aci = core.db.borrow().self_aci().to_owned();
    let ts_server = meta.server_timestamp.timestamp_millis();
    match &content.body {
        ContentBody::DataMessage(dm) => {
            let Some(thread) = thread_of(core, content) else { return Ok(()) };
            if is_blocked(core, &thread, &sender) {
                return Ok(());
            }
            let group_timer = refresh_group(core, &thread, dm).await;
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
            }
            match &sm.content {
                Some(sync_message::Content::Blocked(b)) => {
                    crate::profile::apply_blocked_sync(core, b);
                    crate::sync::set(core, "blocked", "done", Some(b.acis.len() + b.acis_binary.len() + b.group_ids.len()), None);
                }
                Some(sync_message::Content::Verified(v)) => crate::profile::apply_verified_sync(core, v),
                Some(sync_message::Content::Configuration(c)) => {
                    crate::options::apply_config_sync(core, c);
                    crate::sync::set(core, "config", "done", None, None);
                }
                Some(sync_message::Content::FetchLatest(f)) => match f.r#type() {
                    sync_message::fetch_latest::Type::LocalProfile => crate::profile::refetch_profile(core, &self_aci),
                    sync_message::fetch_latest::Type::StorageManifest => crate::sync::storage(core),
                    other => trace!(kind = ?other, "fetch-latest request not handled"),
                },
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
            let changed = core.db.borrow().apply_receipt(&sender, &ts, status, ts_server)?;
            for id in changed {
                core.emit_message(id, false);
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
        ContentBody::CallMessage(cm) => {
            if let Some(offer) = &cm.offer {
                let video = offer.r#type() == call_message::offer::Type::OfferVideoCall;
                core.emit.emit("call_incoming", json!({"thread": ids::contact_thread(&sender), "video": video}));
            }
        }
        ContentBody::NullMessage(_) => {}
        ContentBody::StoryMessage(_) => trace!("story not handled"),
        ContentBody::DecryptionErrorMessage(_) => trace!("decryption error message not handled"),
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
    let created = ensure_thread(core, thread);

    if let Some(data_message::Delete { target_sent_timestamp: Some(t) }) = &dm.delete {
        let id = core.db.borrow().apply_remote_delete(author, *t as i64)?;
        if let Some(id) = id {
            core.emit_message(id, false);
            core.emit_thread(thread);
            core.emit_unread_total();
        }
        return Ok(());
    }
    if let Some(r) = &dm.reaction {
        let target = ids::aci_of(r.target_author_aci.as_deref(), r.target_author_aci_binary.as_deref());
        if let (Some(target), Some(target_ts)) = (target, r.target_sent_timestamp) {
            let id = core.db.borrow().apply_reaction(
                &target,
                target_ts as i64,
                author,
                r.emoji.as_deref().unwrap_or_default(),
                r.remove.unwrap_or(false),
                ts,
            )?;
            if let Some(id) = id {
                core.emit_message(id, false);
            }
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
        ..Default::default()
    };
    let explicit_timer = flags & FLAG_EXPIRATION_TIMER_UPDATE != 0;
    let is_group_change = dm.group_v2.as_ref().is_some_and(|g| g.group_change.is_some());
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
        group_timer.filter(|_| is_group_change && msg.body.is_empty() && dm.attachments.is_empty())
    };
    if let Some(secs) = timer_update {
        msg.kind = "system".into();
        msg.body = format!("expire_timer:{secs}");
        msg.expires_in = 0;
        msg.read = true;
    } else if explicit_timer && dm.group_v2.is_none() {
        // A stale timer update (older version than the known one).
        if created {
            core.emit_thread(thread);
        }
        return Ok(());
    } else if is_group_change && msg.body.is_empty() && dm.attachments.is_empty() {
        msg.kind = "system".into();
        msg.body = "group_update".into();
        msg.read = true;
    } else if msg.body.is_empty() && dm.attachments.is_empty() && dm.sticker.is_none() {
        // Profile key updates, polls, payments and other content without visible message.
        if created {
            core.emit_thread(thread);
        }
        return Ok(());
    }
    if let Some(q) = &dm.quote {
        if let (Some(qa), Some(qid)) = (ids::aci_of(q.author_aci.as_deref(), q.author_aci_binary.as_deref()), q.id) {
            msg.quote = Some((qa, qid as i64, q.text.clone().unwrap_or_default()));
        }
    }
    msg.attachments = dm.attachments.iter().enumerate().map(|(i, a)| attachment_json(i, a)).collect();
    if let Some(sticker) = dm.sticker.as_ref().and_then(|s| s.data.as_ref()) {
        let mut a = attachment_json(msg.attachments.len(), sticker);
        a["sticker"] = json!(true);
        msg.attachments.push(a);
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
    let id = core
        .db
        .borrow()
        .apply_edit(author, target as i64, dm.body.as_deref().unwrap_or_default(), edit_ts)?;
    if let Some(id) = id {
        core.emit_message(id, false);
        core.emit_thread(thread);
    }
    Ok(())
}

/// Emits "notify" for a new, unread, unmuted message from someone else.
fn notify(core: &Core, thread: &str, id: i64, author: &str, msg: &NewMessage) {
    let db = core.db.borrow();
    if db.thread_muted(thread, now_ms()).unwrap_or(false) || author == db.self_aci() {
        return;
    }
    let t = db.thread_json(thread).ok().flatten().unwrap_or(Value::Null);
    let sender_name = db.display_name(author).unwrap_or_default();
    let body = if msg.body.is_empty() {
        msg.attachments.first().and_then(|a| a["mime"].as_str()).unwrap_or_default().to_owned()
    } else {
        msg.body.clone()
    };
    core.emit.emit(
        "notify",
        json!({
            "thread": thread,
            "message_id": id,
            "title": t["title"],
            "body": body,
            "sender_name": sender_name,
            "avatar": t["avatar"],
        }),
    );
}

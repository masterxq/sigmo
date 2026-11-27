// SPDX-License-Identifier: AGPL-3.0-or-later
//! Outgoing actions and the persistent outgoing queue.
//!
//! Every action is applied to the timeline at once and queued in the `outbox` table. The outbox worker sends
//! queued items in order while the connection is online (after the first `queue_empty`), so nothing is lost
//! when the network or the process goes away. Status of a message: pending -> sent -> delivered -> read, or
//! failed after a permanent error or too many attempts.

use std::rc::Rc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use presage::libsignal_service::content::ContentBody;
use presage::libsignal_service::prelude::MessageSenderError;
use presage::libsignal_service::proto::{
    data_message, receipt_message, sync_message, typing_message, AttachmentPointer, DataMessage, EditMessage,
    GroupContextV2, ReceiptMessage, SyncMessage, TypingMessage,
};
use presage::libsignal_service::protocol::{Aci, ServiceId};
use presage::libsignal_service::sender::AttachmentSpec;
use serde_json::{json, Value};
use base64::Engine;
use presage::libsignal_service::prelude::ProtobufMessage;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::core::Core;
use crate::ids::{self, ThreadRef};
use crate::timeline::{now_ms, NewMessage, OutboxItem, ThreadField};

const MAX_ATTEMPTS: i64 = 5;
const EDIT_WINDOW_MS: i64 = 24 * 3600 * 1000;

fn s<'a>(cmd: &'a Value, k: &str) -> &'a str {
    cmd[k].as_str().unwrap_or_default()
}

fn thread_arg(cmd: &Value) -> Result<(String, ThreadRef)> {
    let t = s(cmd, "thread").to_owned();
    let r = ids::parse_thread(&t)?;
    Ok((t, r))
}

fn require_registered(core: &Core) -> Result<()> {
    if core.manager.borrow().is_none() {
        bail!("not_registered");
    }
    Ok(())
}

/// Next free timestamp for our own messages ((author, ts) identifies a message).
pub(crate) fn own_timestamp(core: &Core) -> i64 {
    let db = core.db.borrow();
    let me = db.self_aci().to_owned();
    let mut ts = now_ms();
    while db.find_message(&me, ts).ok().flatten().is_some() {
        ts += 1;
    }
    ts
}

fn queue(core: &Core, kind: &str, thread: &str, payload: Value, message_id: Option<i64>) -> Result<()> {
    core.db.borrow().outbox_push(kind, thread, &payload, message_id)?;
    core.outbox_wake.notify_one();
    Ok(())
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn unb64(s: &str) -> Result<Vec<u8>> {
    Ok(base64::engine::general_purpose::STANDARD.decode(s)?)
}

/// Queues a sync message to our other devices; it is sent with padding once online.
pub(crate) fn queue_sync(core: &Core, content: sync_message::Content) -> Result<()> {
    let message = SyncMessage { content: Some(content), ..Default::default() };
    queue(core, "sync", ids::SELF_THREAD, json!({"proto": b64(&message.encode_to_vec())}), None)
}

// ---------------------------------------------------------------------------------------------------- commands

/// An attachment of the `send` command or of a queued message: a path, or `{path, voice_note}`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OutgoingFile {
    pub path: String,
    pub voice_note: bool,
}

pub(crate) fn outgoing_files(v: &Value) -> Vec<OutgoingFile> {
    v.as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|a| match a {
            Value::String(p) => Some(OutgoingFile { path: p.clone(), voice_note: false }),
            Value::Object(o) => Some(OutgoingFile {
                path: o.get("path")?.as_str()?.to_owned(),
                voice_note: o.get("voice_note").and_then(Value::as_bool).unwrap_or(false),
            }),
            _ => None,
        })
        .filter(|f| !f.path.is_empty())
        .collect()
}

/// Creates the thread of an outgoing action if needed (groups must exist).
fn ensure_own_thread(core: &Core, thread: &str, tref: &ThreadRef) -> Result<()> {
    let db = core.db.borrow();
    if db.thread_exists(thread)? {
        return Ok(());
    }
    let kind = match tref {
        ThreadRef::Contact(_) => "contact",
        ThreadRef::Group(_) => bail!("unknown group"),
        ThreadRef::SelfNote => "self",
    };
    db.ensure_thread(thread, kind, "")?;
    if let ThreadRef::Contact(u) = tref {
        db.refresh_contact_thread_title(&u.to_string())?;
    }
    Ok(())
}

pub async fn send(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    require_registered(core)?;
    let (thread, tref) = thread_arg(cmd)?;
    let body = s(cmd, "body").to_owned();
    let files = outgoing_files(&cmd["attachments"]);
    if body.trim().is_empty() && files.is_empty() {
        bail!("empty message");
    }
    let mut attachments = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let path = &f.path;
        let meta = std::fs::metadata(path).with_context(|| format!("cannot read {path}"))?;
        let mime = mime_guess::from_path(path).first_or_octet_stream().to_string();
        let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut a = json!({"index": i, "mime": mime, "file": path, "thumb": "", "width": 0, "height": 0,
            "size": meta.len(), "name": name, "voice_note": f.voice_note, "state": "ready"});
        if mime.starts_with("audio/") {
            if let Some(ms) = crate::audio::file_duration_ms(path) {
                a["duration_ms"] = json!(ms);
            }
        }
        attachments.push(a);
    }
    let quote = match (cmd["quote"]["author"].as_str(), cmd["quote"]["ts"].as_i64()) {
        (Some(a), Some(t)) => {
            let qbody = {
                let db = core.db.borrow();
                db.find_message(a, t)?
                    .and_then(|(id, _)| db.message_json(id).ok().flatten())
                    .and_then(|m| m["body"].as_str().map(str::to_owned))
                    .unwrap_or_default()
            };
            Some((a.to_owned(), t, qbody))
        }
        _ => None,
    };
    let ts = own_timestamp(core);
    let expires_in = core.db.borrow().expire_timer(&thread).map(|(t, _)| t).unwrap_or(0);
    ensure_own_thread(core, &thread, &tref)?;
    let id = {
        let db = core.db.borrow();
        let me = db.self_aci().to_owned();
        let id = db.insert_message(&NewMessage {
            thread: thread.clone(),
            author: me,
            outgoing: true,
            ts,
            status: "pending".into(),
            body: body.clone(),
            kind: "text".into(),
            quote: quote.clone(),
            attachments,
            expires_in,
            read: true,
            local_id: s(cmd, "local_id").to_owned(),
            ..Default::default()
        })?
        .ok_or_else(|| anyhow!("duplicate timestamp"))?;
        // Sending ends the draft, as in other Signal clients.
        db.set_thread_field(&thread, ThreadField::Draft, String::new().into())?;
        id
    };
    let payload = json!({
        "ts": ts,
        "body": body,
        "quote": quote.map(|(a, t, b)| json!({"author": a, "ts": t, "body": b})),
        "attachments": files.iter().map(|f| json!({"path": f.path, "voice_note": f.voice_note})).collect::<Vec<_>>(),
        "expires_in": expires_in,
    });
    queue(core, "message", &thread, payload, Some(id))?;
    if expires_in > 0 {
        core.expiry_wake.notify_one();
    }
    core.emit_message(id, true);
    core.emit_thread(&thread);
    Ok(json!({"message_id": id, "ts": ts}))
}

pub async fn react(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    require_registered(core)?;
    let (thread, _) = thread_arg(cmd)?;
    let target_author = s(cmd, "target_author").to_owned();
    let target_ts = cmd["target_ts"].as_i64().ok_or_else(|| anyhow!("missing target_ts"))?;
    let emoji = s(cmd, "emoji").to_owned();
    let remove = cmd["remove"].as_bool().unwrap_or(false);
    if emoji.is_empty() {
        bail!("missing emoji");
    }
    let ts = now_ms();
    let id = {
        let db = core.db.borrow();
        let me = db.self_aci().to_owned();
        db.apply_reaction(&target_author, target_ts, &me, &emoji, remove, ts)?
            .ok_or_else(|| anyhow!("message not found"))?
    };
    queue(
        core,
        "reaction",
        &thread,
        json!({"ts": ts, "target_author": target_author, "target_ts": target_ts, "emoji": emoji, "remove": remove}),
        None,
    )?;
    core.emit_message(id, false);
    Ok(json!({"message_id": id}))
}

pub async fn edit(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    require_registered(core)?;
    let (thread, _) = thread_arg(cmd)?;
    let target_ts = cmd["target_ts"].as_i64().ok_or_else(|| anyhow!("missing target_ts"))?;
    let body = s(cmd, "body").to_owned();
    if body.trim().is_empty() {
        bail!("empty message");
    }
    if now_ms() - target_ts > EDIT_WINDOW_MS {
        bail!("edit_window_expired");
    }
    let ts = own_timestamp(core);
    let id = {
        let db = core.db.borrow();
        let me = db.self_aci().to_owned();
        db.apply_edit(&me, target_ts, &body, ts)?.ok_or_else(|| anyhow!("message not found"))?
    };
    queue(core, "edit", &thread, json!({"ts": ts, "target_ts": target_ts, "body": body}), Some(id))?;
    core.emit_message(id, false);
    core.emit_thread(&thread);
    Ok(json!({"message_id": id}))
}

pub async fn delete(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (thread, _) = thread_arg(cmd)?;
    let target_author = s(cmd, "target_author").to_owned();
    let target_ts = cmd["target_ts"].as_i64().ok_or_else(|| anyhow!("missing target_ts"))?;
    let everyone = s(cmd, "scope") == "everyone";
    let (id, me) = {
        let db = core.db.borrow();
        let id = db.find_message(&target_author, target_ts)?.map(|(id, _)| id).ok_or_else(|| anyhow!("message not found"))?;
        (id, db.self_aci().to_owned())
    };
    if everyone {
        require_registered(core)?;
        if target_author != me {
            bail!("only own messages can be deleted for everyone");
        }
        core.db.borrow().apply_remote_delete(&me, target_ts)?;
        queue(core, "delete", &thread, json!({"ts": own_timestamp(core), "target_ts": target_ts}), None)?;
        core.emit_message(id, false);
    } else {
        core.db.borrow().delete_local(id)?;
        core.emit.emit("message_removed", json!({"thread": thread, "id": id}));
    }
    core.emit_thread(&thread);
    core.emit_unread_total();
    Ok(json!({"message_id": id}))
}

pub async fn mark_read(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (thread, _) = thread_arg(cmd)?;
    let up_to = cmd["up_to_ts"].as_i64().unwrap_or(i64::MAX);
    let refs = core.db.borrow().mark_read(&thread, up_to)?;
    core.expiry_wake.notify_one();
    core.emit_thread(&thread);
    core.emit_unread_total();
    if !refs.is_empty() && core.manager.borrow().is_some() {
        let refs: Vec<Value> = refs.iter().map(|(a, t)| json!({"author": a, "ts": t})).collect();
        // Without read receipts only our other devices learn about it.
        let receipts = crate::options::current(core).read_receipts;
        queue(core, "read", &thread, json!({"refs": refs, "receipts": receipts}), None)?;
    }
    Ok(json!({"count": refs.len()}))
}

pub async fn typing(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (thread, tref) = thread_arg(cmd)?;
    let started = cmd["started"].as_bool().unwrap_or(true);
    if !core.online.get() || !crate::options::current(core).typing_indicators {
        return Ok(json!({"sent": false}));
    }
    let ts = now_ms() as u64;
    let group_id = match tref {
        ThreadRef::SelfNote => return Ok(json!({"sent": false})),
        ThreadRef::Group(gid) => Some(hex::decode(gid)?),
        ThreadRef::Contact(_) => None,
    };
    let msg = TypingMessage {
        timestamp: Some(ts),
        action: Some(if started { typing_message::Action::Started } else { typing_message::Action::Stopped }.into()),
        group_id,
    };
    deliver(core, &thread, ContentBody::TypingMessage(msg), ts).await?;
    Ok(json!({"sent": true}))
}

/// `thread_set_expiry {thread, seconds}`: disappearing messages for a chat (0 = off). One-to-one chats and the
/// note to self get a timer update message through the queue; groups change their group state on the server.
pub async fn thread_set_expiry(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    require_registered(core)?;
    let (thread, tref) = thread_arg(cmd)?;
    let seconds = cmd["seconds"].as_i64().ok_or_else(|| anyhow!("missing seconds"))?;
    let seconds = u32::try_from(seconds).map_err(|_| anyhow!("invalid seconds: {seconds}"))?;
    if let ThreadRef::Group(_) = tref {
        return crate::groups::set_expiry(core, &thread, seconds).await;
    }
    ensure_own_thread(core, &thread, &tref)?;
    let ts = own_timestamp(core);
    let (id, version) = {
        let db = core.db.borrow();
        let version = db.change_expire_timer(&thread, i64::from(seconds))?;
        let id = db
            .insert_message(&NewMessage {
                thread: thread.clone(),
                author: db.self_aci().to_owned(),
                outgoing: true,
                ts,
                status: "pending".into(),
                body: format!("expire_timer:{seconds}"),
                kind: "system".into(),
                read: true,
                ..Default::default()
            })?
            .ok_or_else(|| anyhow!("duplicate timestamp"))?;
        (id, version)
    };
    queue(core, "expire_timer", &thread, json!({"ts": ts, "seconds": seconds, "version": version}), Some(id))?;
    core.emit_message(id, true);
    core.emit_thread(&thread);
    Ok(json!({"thread": thread, "seconds": seconds}))
}

pub fn set_draft(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (thread, _) = thread_arg(cmd)?;
    core.db.borrow().set_thread_field(&thread, ThreadField::Draft, s(cmd, "text").to_owned().into())?;
    core.emit_thread(&thread);
    Ok(json!({}))
}

pub fn thread_delete(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (thread, _) = thread_arg(cmd)?;
    core.db.borrow().delete_thread(&thread)?;
    core.emit.emit("thread_removed", json!({"thread": thread}));
    core.emit_unread_total();
    Ok(json!({}))
}

pub fn thread_archive(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (thread, _) = thread_arg(cmd)?;
    let archived = cmd["archived"].as_bool().unwrap_or(true);
    core.db.borrow().set_thread_field(&thread, ThreadField::Archived, i64::from(archived).into())?;
    core.emit_thread(&thread);
    Ok(json!({}))
}

pub fn thread_mute(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (thread, _) = thread_arg(cmd)?;
    let until = cmd["until"].as_i64().unwrap_or(0);
    core.db.borrow().set_thread_field(&thread, ThreadField::Muted, until.into())?;
    core.emit_thread(&thread);
    core.emit_unread_total();
    Ok(json!({}))
}

// ------------------------------------------------------------------------------------------------------ outbox

/// Sends queued items whenever woken while online; retries after reconnects.
pub async fn outbox_worker(core: Rc<Core>) {
    loop {
        // Retry only while online; `queue_empty` of the next connection wakes the worker anyway.
        let pending = core.online.get()
            && core.proof_required.borrow().is_none()
            && core.db.borrow().outbox_len().unwrap_or(0) > 0;
        if pending {
            // Periodic retry for items that failed while still online.
            let _ = tokio::time::timeout(RETRY_INTERVAL, core.outbox_wake.notified()).await;
        } else {
            // Nothing to retry: no timer, so an idle core does not wake up.
            core.outbox_wake.notified().await;
        }
        if core.online.get() {
            flush_outbox(&core).await;
        }
    }
}

const RETRY_INTERVAL: Duration = Duration::from_secs(60);

/// Deletes messages whose disappearing timer ran out.
pub async fn expiry_worker(core: Rc<Core>) {
    loop {
        let expired = core.db.borrow().expire_messages(now_ms()).unwrap_or_default();
        let mut threads: Vec<String> = Vec::new();
        for (thread, id) in expired {
            core.emit.emit("message_removed", json!({"thread": thread, "id": id}));
            if !threads.contains(&thread) {
                threads.push(thread);
            }
        }
        for t in &threads {
            core.emit_thread(t);
        }
        // Sleep until the next message is due; reading or sending one with a timer wakes the worker early.
        let next = core.db.borrow().next_expiry().ok().flatten();
        let wait = next.map_or(EXPIRY_MAX_SLEEP, |t| {
            Duration::from_millis(u64::try_from(t - now_ms()).unwrap_or(0)).min(EXPIRY_MAX_SLEEP)
        });
        let _ = tokio::time::timeout(wait, core.expiry_wake.notified()).await;
    }
}

/// Upper bound for the expiry worker's sleep, in case a wake-up was missed.
const EXPIRY_MAX_SLEEP: Duration = Duration::from_secs(600);

/// Flushes the queue and waits for a running flush, for at most `limit`.
pub async fn finish_pending(core: &Rc<Core>, limit: Duration) {
    let _ = tokio::time::timeout(limit, async {
        flush_outbox(core).await;
        while core.flushing.get() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
}

/// Resets `Core::flushing` also when a flush is cancelled (a timeout or an aborted task drops it mid-send).
pub(crate) struct FlushGuard<'a>(pub(crate) &'a Core);

impl Drop for FlushGuard<'_> {
    fn drop(&mut self) {
        self.0.flushing.set(false);
    }
}

/// Sends all queued items in order, then the delivery receipts (batched per sender; they never hold up
/// messages). Stops at the first temporary failure (the network is probably gone) and while the server asks
/// for a captcha.
pub async fn flush_outbox(core: &Rc<Core>) {
    if core.flushing.replace(true) {
        return;
    }
    let _guard = FlushGuard(core);
    if core.proof_required.borrow().is_some() {
        return;
    }
    let items = core.db.borrow().outbox_items().unwrap_or_default();
    if items.is_empty() {
        return;
    }
    let (receipts, items): (Vec<_>, Vec<_>) = items.into_iter().partition(|i| i.kind == "delivery");
    let (mut sent, mut failed) = (0usize, 0usize);
    for item in items {
        if !core.online.get() {
            return;
        }
        match send_item(core, &item).await {
            Ok(()) => {
                sent += 1;
                if let Err(e) = core.db.borrow().outbox_done(item.id) {
                    warn!(error = %e, "cannot remove a sent item from the outbox");
                }
                if let Some(id) = item.message_id.filter(|_| carries_message(&item)) {
                    mark_status(core, id, "sent");
                }
            }
            Err(e) => {
                failed += 1;
                if !on_send_error(core, &item, &e) {
                    info!(sent, failed, "outbox flush interrupted");
                    return;
                }
            }
        }
    }
    let receipts = send_receipts(core, receipts).await;
    if sent + failed + receipts > 0 {
        info!(sent, failed, receipts, "outbox flushed");
    }
}

/// Sends queued delivery receipts, one message per sender. Returns the number of receipts sent.
async fn send_receipts(core: &Rc<Core>, items: Vec<OutboxItem>) -> usize {
    let mut by_author: Vec<(String, Vec<u64>, Vec<OutboxItem>)> = Vec::new();
    for item in items {
        let author = item.payload["author"].as_str().unwrap_or_default().to_owned();
        let ts = item.payload["ts"].as_u64().unwrap_or(0);
        match by_author.iter_mut().find(|(a, _, _)| *a == author) {
            Some((_, list, its)) => {
                list.push(ts);
                its.push(item);
            }
            None => by_author.push((author, vec![ts], vec![item])),
        }
    }
    let mut sent = 0;
    for (author, timestamps, items) in by_author {
        if !core.online.get() {
            break;
        }
        let result = async {
            let u = Uuid::parse_str(&author).map_err(|_| anyhow!("permanent: bad author"))?;
            let receipt = ReceiptMessage { r#type: Some(receipt_message::Type::Delivery.into()), timestamp: timestamps };
            let mut manager = core.manager()?;
            manager.send_message(ServiceId::Aci(Aci::from(u)), receipt, now_ms() as u64).await?;
            anyhow::Ok(())
        }
        .await;
        match result {
            Ok(()) => {
                sent += items.len();
                for item in &items {
                    let _ = core.db.borrow().outbox_done(item.id);
                }
            }
            Err(e) => {
                // A receipt that cannot be sent costs attempts but never blocks the others.
                for item in &items {
                    if !on_send_error(core, item, &e) && matches!(classify(&e), Failure::Network | Failure::Proof { .. }) {
                        return sent;
                    }
                }
            }
        }
    }
    sent
}

/// Handles a failed item. Returns true when the flush may go on with the next item.
pub(crate) fn on_send_error(core: &Core, item: &OutboxItem, e: &anyhow::Error) -> bool {
    let text = format!("{e:#}");
    let failure = classify(e);
    match &failure {
        Failure::Proof { token, options } if options.iter().any(|o| o == "recaptcha") => {
            // The server wants a captcha before it accepts more messages: keep the queue, ask the user.
            warn!(kind = %item.kind, "sending needs a captcha");
            *core.proof_required.borrow_mut() = Some(token.clone());
            core.emit.emit("captcha_required", json!({"scope": "send", "token": token, "options": options}));
            return false;
        }
        Failure::Network => {
            // The connection broke mid-send: not the item's fault, so it costs no attempt. Signal identifies a
            // message by (author, timestamp), so sending it again after an unclear outcome is harmless.
            warn!(kind = %item.kind, error = %text, "sending interrupted");
            return false;
        }
        _ => {}
    }
    let permanent = matches!(failure, Failure::Permanent | Failure::Proof { .. });
    let attempts = core.db.borrow().outbox_failed(item.id, &text).unwrap_or_else(|e| {
        warn!(error = %e, "cannot record a failed attempt");
        MAX_ATTEMPTS
    });
    warn!(kind = %item.kind, attempts, permanent, error = %text, "sending failed");
    if permanent || attempts >= MAX_ATTEMPTS {
        let _ = core.db.borrow().outbox_done(item.id);
        if let Some(id) = item.message_id.filter(|_| carries_message(item)) {
            mark_status(core, id, "failed");
        }
        core.emit_error("send", text);
        true
    } else {
        false
    }
}

/// Whether the item's `message_id` is the message it sends (its status follows the item), not a message it
/// refers to (edits).
fn carries_message(item: &OutboxItem) -> bool {
    matches!(item.kind.as_str(), "message" | "expire_timer")
}

fn mark_status(core: &Core, id: i64, status: &str) {
    let _ = core.db.borrow().set_status(id, status);
    core.emit_message(id, false);
}

#[derive(Debug, PartialEq)]
pub(crate) enum Failure {
    /// The server requires a challenge (captcha or push) before it accepts messages.
    Proof { token: String, options: Vec<String> },
    /// Connection trouble; try again later.
    Network,
    /// Retrying cannot help.
    Permanent,
    Other,
}

fn classify_service(e: &presage::libsignal_service::push_service::ServiceError) -> Failure {
    use presage::libsignal_service::push_service::ServiceError as S;
    match e {
        S::ProofRequiredError(p) => Failure::Proof { token: p.token.clone(), options: p.options.clone() },
        S::UnregisteredRecipient => Failure::Permanent,
        S::Timeout { .. } | S::SendError { .. } | S::IO(_) | S::WsError(_) | S::WsClosing { .. } => Failure::Network,
        _ => Failure::Other,
    }
}

pub(crate) fn classify(e: &anyhow::Error) -> Failure {
    type PresageError = presage::Error<presage_store_sqlite::SqliteStoreError>;
    if e.downcast_ref::<std::io::Error>().is_some() {
        return Failure::Permanent; // our own attachment file vanished
    }
    for cause in e.chain() {
        if let Some(p) = cause.downcast_ref::<PresageError>() {
            return match p {
                PresageError::MessageSenderError(m) => match &**m {
                    MessageSenderError::ProofRequired { token, options } => {
                        Failure::Proof { token: token.clone(), options: options.clone() }
                    }
                    MessageSenderError::NotFound { .. } | MessageSenderError::UntrustedIdentity { .. } => {
                        Failure::Permanent
                    }
                    MessageSenderError::ServiceError(s) => classify_service(s),
                    _ => Failure::Other,
                },
                PresageError::ServiceError(s) => classify_service(s),
                PresageError::Timeout(_) | PresageError::MessagePipeInterruptedError => Failure::Network,
                _ => Failure::Other,
            };
        }
        if let Some(s) = cause.downcast_ref::<presage::libsignal_service::push_service::ServiceError>() {
            return classify_service(s);
        }
        if cause.to_string().starts_with("permanent:") {
            return Failure::Permanent;
        }
    }
    Failure::Other
}

/// `submit_captcha {token?, captcha}`: answers the server's challenge (token from `captcha_required`; missing =
/// the pending one) and restarts the outgoing queue.
pub async fn submit_captcha(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let captcha = s(cmd, "captcha").trim();
    let captcha = captcha.strip_prefix("signalcaptcha://").unwrap_or(captcha).trim_end_matches('/').to_owned();
    if captcha.is_empty() {
        bail!("missing captcha");
    }
    let token = match s(cmd, "token") {
        "" => core.proof_required.borrow().clone().ok_or_else(|| anyhow!("no_challenge"))?,
        t => t.to_owned(),
    };
    let manager = core.manager()?;
    manager.submit_recaptcha_challenge(&token, &captcha).await.map_err(|e| anyhow!("captcha rejected: {e}"))?;
    core.proof_required.borrow_mut().take();
    core.outbox_wake.notify_one();
    Ok(json!({}))
}

fn master_key(core: &Core, thread: &str) -> Result<[u8; 32]> {
    let mk = core.db.borrow().thread_master_key(thread)?.ok_or_else(|| anyhow!("permanent: unknown group"))?;
    mk.as_slice().try_into().map_err(|_| anyhow!("permanent: invalid group master key"))
}

fn group_context(core: &Core, thread: &str) -> Result<GroupContextV2> {
    let mk = master_key(core, thread)?;
    let revision = core.db.borrow().thread_revision(thread)?.ok_or_else(|| anyhow!("permanent: unknown group"))?;
    Ok(GroupContextV2 { master_key: Some(mk.to_vec()), revision: Some(revision as u32), group_change: None })
}

/// Sends one content to a thread (contact, group or note to self).
async fn deliver(core: &Rc<Core>, thread: &str, body: ContentBody, ts: u64) -> Result<()> {
    let mut manager = core.manager()?;
    match ids::parse_thread(thread)? {
        ThreadRef::Contact(u) => {
            manager.send_message(ServiceId::Aci(Aci::from(u)), body, ts).await?;
        }
        ThreadRef::SelfNote => {
            let me = manager.registration_data().service_ids.aci();
            manager.send_message(ServiceId::Aci(me), body, ts).await?;
        }
        ThreadRef::Group(_) => {
            let mk = master_key(core, thread)?;
            manager.send_message_to_group(&mk, body, ts).await?;
        }
    }
    Ok(())
}

/// A data message with the thread's group context and its current disappearing-messages timer. Every message
/// of a one-to-one chat carries timer and timer version, as in Signal's clients (a receiver adopts a timer with a
/// newer version); groups keep the timer in the group state.
pub(crate) fn data_message_base(core: &Core, thread: &str, ts: u64) -> Result<DataMessage> {
    let mut dm = DataMessage { timestamp: Some(ts), ..Default::default() };
    let (timer, version) = core.db.borrow().expire_timer(thread)?;
    dm.expire_timer = u32::try_from(timer).ok().filter(|t| *t > 0);
    if thread.starts_with("g:") {
        dm.group_v2 = Some(group_context(core, thread)?);
    } else {
        dm.expire_timer_version = Some(u32::try_from(version).unwrap_or(1).max(1));
    }
    Ok(dm)
}

/// Largest attachment the service accepts.
const MAX_ATTACHMENT_BYTES: u64 = 100 * 1024 * 1024;

async fn upload(core: &Rc<Core>, files: &[OutgoingFile]) -> Result<Vec<AttachmentPointer>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let mut specs = Vec::new();
    for f in files {
        let size = std::fs::metadata(&f.path)?.len();
        if size > MAX_ATTACHMENT_BYTES {
            bail!("permanent: attachment too large ({size} bytes)");
        }
        let bytes = std::fs::read(&f.path)?;
        let p = std::path::Path::new(&f.path);
        specs.push((
            AttachmentSpec {
                content_type: mime_guess::from_path(p).first_or_octet_stream().to_string(),
                length: bytes.len(),
                file_name: p.file_name().map(|n| n.to_string_lossy().into_owned()),
                preview: None,
                voice_note: f.voice_note.then_some(true),
                borderless: None,
                width: None,
                height: None,
                caption: None,
                blur_hash: None,
            },
            bytes,
        ));
    }
    let manager = core.manager()?;
    manager
        .upload_attachments(specs)
        .await?
        .into_iter()
        .map(|r| r.map_err(|e| anyhow!("attachment upload failed: {e}")))
        .collect()
}

/// Attachments of a queued message: uploaded once, the pointers are kept in the item for later attempts.
async fn item_attachments(core: &Rc<Core>, item: &OutboxItem) -> Result<Vec<AttachmentPointer>> {
    let p = &item.payload;
    if let Some(done) = p["uploaded"].as_array() {
        return done
            .iter()
            .map(|v| Ok(AttachmentPointer::decode(unb64(v.as_str().unwrap_or_default())?.as_slice())?))
            .collect();
    }
    let pointers = upload(core, &outgoing_files(&p["attachments"])).await?;
    if !pointers.is_empty() {
        let mut payload = p.clone();
        payload["uploaded"] = json!(pointers.iter().map(|a| b64(&a.encode_to_vec())).collect::<Vec<_>>());
        if let Err(e) = core.db.borrow().outbox_set_payload(item.id, &payload) {
            warn!(error = %e, "cannot keep the uploaded attachments");
        }
    }
    Ok(pointers)
}

/// The request of a sync from the primary device.
fn sync_request(what: &str) -> Result<SyncMessage> {
    use sync_message::request::Type;
    let t = match what {
        "contacts" => Type::Contacts,
        "blocked" => Type::Blocked,
        "config" => Type::Configuration,
        other => bail!("permanent: unknown sync request {other}"),
    };
    Ok(SyncMessage { content: Some(sync_message::Content::Request(sync_message::Request { r#type: Some(t.into()) })), ..Default::default() })
}

async fn send_sync(core: &Rc<Core>, message: SyncMessage) -> Result<()> {
    let message = SyncMessage { padding: SyncMessage::with_padding(&mut rand::rng()).padding, ..message };
    let mut manager = core.manager()?;
    let me = manager.registration_data().service_ids.aci();
    manager.send_message(ServiceId::Aci(me), message, now_ms() as u64).await?;
    Ok(())
}

async fn send_item(core: &Rc<Core>, item: &OutboxItem) -> Result<()> {
    let p = &item.payload;
    let ts = p["ts"].as_i64().unwrap_or_else(now_ms) as u64;
    debug!(kind = %item.kind, thread = %item.thread, ts, "sending");
    match item.kind.as_str() {
        "message" => {
            let mut dm = data_message_base(core, &item.thread, ts)?;
            let body = p["body"].as_str().unwrap_or_default();
            if !body.is_empty() {
                dm.body = Some(body.to_owned());
            }
            if let (Some(a), Some(t)) = (p["quote"]["author"].as_str(), p["quote"]["ts"].as_i64()) {
                let aci = Uuid::parse_str(a)?;
                dm.quote = Some(data_message::Quote {
                    id: Some(t as u64),
                    author_aci: Some(aci.to_string()),
                    author_aci_binary: Some(aci.as_bytes().to_vec()),
                    text: p["quote"]["body"].as_str().map(str::to_owned),
                    r#type: Some(data_message::quote::Type::Normal.into()),
                    ..Default::default()
                });
            }
            dm.attachments = item_attachments(core, item).await?;
            deliver(core, &item.thread, dm.into(), ts).await
        }
        "expire_timer" => {
            let mut dm = data_message_base(core, &item.thread, ts)?;
            dm.flags = Some(crate::receive::FLAG_EXPIRATION_TIMER_UPDATE);
            dm.expire_timer = Some(p["seconds"].as_u64().and_then(|s| u32::try_from(s).ok()).unwrap_or(0));
            dm.expire_timer_version = p["version"].as_u64().and_then(|v| u32::try_from(v).ok());
            deliver(core, &item.thread, dm.into(), ts).await
        }
        "reaction" => {
            let mut dm = data_message_base(core, &item.thread, ts)?;
            let target = Uuid::parse_str(p["target_author"].as_str().unwrap_or_default())?;
            dm.reaction = Some(data_message::Reaction {
                emoji: p["emoji"].as_str().map(str::to_owned),
                remove: Some(p["remove"].as_bool().unwrap_or(false)),
                target_author_aci: Some(target.to_string()),
                target_author_aci_binary: Some(target.as_bytes().to_vec()),
                target_sent_timestamp: p["target_ts"].as_i64().map(|t| t as u64),
            });
            deliver(core, &item.thread, dm.into(), ts).await
        }
        "edit" => {
            let mut dm = data_message_base(core, &item.thread, ts)?;
            dm.body = p["body"].as_str().map(str::to_owned);
            let em = EditMessage { target_sent_timestamp: p["target_ts"].as_i64().map(|t| t as u64), data_message: Some(dm) };
            deliver(core, &item.thread, ContentBody::EditMessage(em), ts).await
        }
        "delete" => {
            let mut dm = data_message_base(core, &item.thread, ts)?;
            dm.delete = Some(data_message::Delete { target_sent_timestamp: p["target_ts"].as_i64().map(|t| t as u64) });
            deliver(core, &item.thread, dm.into(), ts).await
        }
        "read" => send_read(core, p).await,
        "sync" => {
            let message = SyncMessage::decode(unb64(p["proto"].as_str().unwrap_or_default())?.as_slice())
                .map_err(|e| anyhow!("permanent: bad sync message: {e}"))?;
            send_sync(core, message).await
        }
        "sync_request" => send_sync(core, sync_request(p["what"].as_str().unwrap_or_default())?).await,
        other => Err(anyhow!("permanent: unknown outbox kind {other}")),
    }
}

/// Read receipts to the authors, and a read sync message to our other devices.
async fn send_read(core: &Rc<Core>, p: &Value) -> Result<()> {
    let mut by_author: Vec<(String, Vec<u64>)> = Vec::new();
    for r in p["refs"].as_array().into_iter().flatten() {
        let (Some(a), Some(t)) = (r["author"].as_str(), r["ts"].as_i64()) else { continue };
        match by_author.iter_mut().find(|(x, _)| x == a) {
            Some((_, list)) => list.push(t as u64),
            None => by_author.push((a.to_owned(), vec![t as u64])),
        }
    }
    let mut manager = core.manager()?;
    let me = manager.registration_data().service_ids.aci();
    let now = now_ms() as u64;
    let receipts = p["receipts"].as_bool().unwrap_or(true);
    for (author, timestamps) in by_author.iter().filter(|_| receipts) {
        let Ok(u) = Uuid::parse_str(author) else { continue };
        if u == Uuid::from(me) {
            continue;
        }
        let receipt = ReceiptMessage { r#type: Some(receipt_message::Type::Read.into()), timestamp: timestamps.clone() };
        manager.send_message(ServiceId::Aci(Aci::from(u)), receipt, now).await?;
    }
    let read: Vec<sync_message::Read> = by_author
        .iter()
        .filter_map(|(a, ts)| Uuid::parse_str(a).ok().map(|u| (u, ts)))
        .flat_map(|(u, ts)| {
            ts.iter().map(move |t| sync_message::Read {
                sender_aci: Some(u.to_string()),
                sender_aci_binary: Some(u.as_bytes().to_vec()),
                timestamp: Some(*t),
            })
        })
        .collect();
    if !read.is_empty() {
        send_sync(core, SyncMessage { read, ..Default::default() }).await?;
    }
    Ok(())
}

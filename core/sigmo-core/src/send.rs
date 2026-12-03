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
    body_range, data_message, receipt_message, sync_message, typing_message, AttachmentPointer, BodyRange,
    DataMessage, EditMessage, GroupContextV2, ReceiptMessage, SyncMessage, TypingMessage,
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
use crate::net::Net;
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
    if matches!(tref, ThreadRef::Group(_)) && !db.thread_exists(thread)? {
        bail!("unknown group");
    }
    db.ensure_thread_of(thread)?;
    Ok(())
}

/// Turns the mentions of an outgoing text (`[{start, length, aci}]`: UTF-16 offsets of the visible `@Name` in
/// `body`) into Signal's form: each mention becomes U+FFFC with a range of length 1. Returns body and ranges.
pub(crate) fn mentions_to_wire(body: &str, mentions: &Value) -> Result<(String, Vec<Value>)> {
    let text: Vec<u16> = body.encode_utf16().collect();
    let mut list = Vec::new();
    for m in mentions.as_array().into_iter().flatten() {
        let (Some(start), Some(len), Some(aci)) = (m["start"].as_u64(), m["length"].as_u64(), m["aci"].as_str()) else {
            bail!("invalid mention");
        };
        list.push((start as usize, len as usize, ids::parse_aci(aci)?.to_string()));
    }
    list.sort_by_key(|m| m.0);
    let (mut out, mut ranges, mut pos) = (Vec::with_capacity(text.len()), Vec::new(), 0);
    for (start, len, aci) in list {
        if start < pos || len == 0 || start + len > text.len() {
            bail!("invalid mention");
        }
        out.extend_from_slice(&text[pos..start]);
        ranges.push(json!({"start": out.len(), "length": 1, "aci": aci}));
        out.push(0xFFFC);
        pos = start + len;
    }
    out.extend_from_slice(&text[pos..]);
    Ok((String::from_utf16(&out)?, ranges))
}

/// Stored body ranges as protobuf (mentions with the ACI as text, which every client reads).
fn body_ranges(ranges: &Value) -> Vec<BodyRange> {
    use body_range::{AssociatedValue, Style};
    ranges
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let value = match (r["aci"].as_str(), r["style"].as_str()) {
                (Some(aci), _) => AssociatedValue::MentionAci(aci.to_owned()),
                (None, Some(style)) => AssociatedValue::Style(
                    match style {
                        "bold" => Style::Bold,
                        "italic" => Style::Italic,
                        "spoiler" => Style::Spoiler,
                        "strikethrough" => Style::Strikethrough,
                        "monospace" => Style::Monospace,
                        _ => return None,
                    }
                    .into(),
                ),
                _ => return None,
            };
            Some(BodyRange {
                start: u32::try_from(r["start"].as_u64()?).ok(),
                length: u32::try_from(r["length"].as_u64()?).ok(),
                associated_value: Some(value),
            })
        })
        .collect()
}

pub async fn send(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    core.require_registered()?;
    let sticker = match cmd["sticker"].is_object() {
        true => Some(crate::stickers::outgoing(core, &cmd["sticker"]).await?),
        false => None,
    };
    queue_message(core, cmd, sticker, true, Release::Queue)
}

/// Checks the fields of `send` (thread, body, mentions, attachments) without sending anything. Returns the thread.
pub(crate) fn check_message(core: &Core, cmd: &Value) -> Result<String> {
    let (thread, tref) = thread_arg(cmd)?;
    let (body, _) = mentions_to_wire(s(cmd, "body"), &cmd["mentions"])?;
    if body.trim().is_empty() && outgoing_files(&cmd["attachments"]).is_empty() {
        bail!("empty message");
    }
    check_group(core, &thread, &tref)?;
    Ok(thread)
}

/// A message to a group needs the group, and us as its member.
fn check_group(core: &Core, thread: &str, tref: &ThreadRef) -> Result<()> {
    if matches!(tref, ThreadRef::Group(_)) {
        if !core.db.borrow().thread_exists(thread)? {
            bail!("unknown group");
        }
        if core.db.borrow().group_left(thread)? {
            bail!("not_member");
        }
    }
    Ok(())
}

/// What becomes of a new outgoing message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Release {
    /// Queued; sent whenever the connection allows.
    Queue,
    /// Queued, but given up (`send_failed:too_late`) when it could not be sent by this time (ms).
    QueueUntil(i64),
    /// Not sent at all: kept as failed, with a note `send_failed:<reason>` in its chat.
    Refuse(&'static str),
}

/// A message of `send` (fields as there, the sticker resolved) into the timeline and, unless refused, the queue.
/// `end_draft`: the user sent it from the input field, which ends the draft (a scheduled message going out does
/// not).
pub(crate) fn queue_message(
    core: &Rc<Core>,
    cmd: &Value,
    sticker: Option<crate::stickers::Outgoing>,
    end_draft: bool,
    release: Release,
) -> Result<Value> {
    let (thread, tref) = thread_arg(cmd)?;
    check_group(core, &thread, &tref)?;
    let (body, ranges) = mentions_to_wire(s(cmd, "body"), &cmd["mentions"])?;
    let mut files = outgoing_files(&cmd["attachments"]);
    if let Some(st) = &sticker {
        // A sticker is a message of its own: its picture travels as the sticker's attachment.
        files = vec![OutgoingFile { path: st.file.clone(), voice_note: false }];
    }
    if body.trim().is_empty() && files.is_empty() {
        bail!("empty message");
    }
    let mut attachments = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let path = &f.path;
        let meta = std::fs::metadata(path).context("cannot read attachment")?;
        let mime = mime_guess::from_path(path).first_or_octet_stream().to_string();
        let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut a = json!({"index": i, "mime": mime, "file": path, "thumb": "", "width": 0, "height": 0,
            "size": meta.len(), "name": name, "voice_note": f.voice_note, "state": "ready"});
        if mime.starts_with("audio/") {
            if let Some(ms) = crate::audio::file_duration_ms(path) {
                a["duration_ms"] = json!(ms);
            }
        }
        if let Some(st) = &sticker {
            a["sticker"] = json!(true);
            a["emoji"] = json!(st.emoji);
            a["pack_id"] = json!(st.pack_id);
            a["sticker_id"] = json!(st.id);
        }
        attachments.push(a);
    }
    let (quote, quote_ranges) = match (cmd["quote"]["author"].as_str(), cmd["quote"]["ts"].as_i64()) {
        (Some(a), Some(t)) => {
            let (qbody, qranges) = core.db.borrow().message_text(a, t)?.unwrap_or_default();
            (Some((a.to_owned(), t, qbody)), qranges)
        }
        _ => (None, Vec::new()),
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
            status: if matches!(release, Release::Refuse(_)) { "failed" } else { "pending" }.into(),
            body: body.clone(),
            kind: "text".into(),
            quote: quote.clone(),
            quote_ranges: quote_ranges.clone(),
            ranges: ranges.clone(),
            attachments,
            expires_in,
            read: true,
            local_id: s(cmd, "local_id").to_owned(),
            ..Default::default()
        })?
        .ok_or_else(|| anyhow!("duplicate timestamp"))?;
        if end_draft {
            // Sending ends the draft, as in other Signal clients.
            db.set_thread_field(&thread, ThreadField::Draft, String::new().into())?;
        }
        id
    };
    let mut payload = json!({
        "ts": ts,
        "body": body,
        "ranges": ranges,
        "quote": quote.map(|(a, t, b)| json!({"author": a, "ts": t, "body": b, "ranges": quote_ranges})),
        "attachments": files.iter().map(|f| json!({"path": f.path, "voice_note": f.voice_note})).collect::<Vec<_>>(),
        "sticker": sticker.map(|st| json!({"pack_id": st.pack_id, "pack_key": st.pack_key, "id": st.id, "emoji": st.emoji})),
        "expires_in": expires_in,
    });
    match release {
        Release::Queue => queue(core, "message", &thread, payload, Some(id))?,
        Release::QueueUntil(by) => {
            payload[SEND_BY] = json!(by);
            queue(core, "message", &thread, payload, Some(id))?;
        }
        Release::Refuse(reason) => {
            core.emit_message(id, true);
            failure_note(core, &thread, reason);
            return Ok(json!({"message_id": id, "ts": ts}));
        }
    }
    if expires_in > 0 {
        core.expiry_wake.notify_one();
    }
    core.emit_message(id, true);
    core.emit_thread(&thread);
    Ok(json!({"message_id": id, "ts": ts}))
}

pub async fn react(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    core.require_registered()?;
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
    core.require_registered()?;
    let (thread, _) = thread_arg(cmd)?;
    let target_ts = cmd["target_ts"].as_i64().ok_or_else(|| anyhow!("missing target_ts"))?;
    let (body, ranges) = mentions_to_wire(s(cmd, "body"), &cmd["mentions"])?;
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
        db.apply_edit(&me, target_ts, &body, &ranges, ts)?.ok_or_else(|| anyhow!("message not found"))?
    };
    queue(core, "edit", &thread, json!({"ts": ts, "target_ts": target_ts, "body": body, "ranges": ranges}), Some(id))?;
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
        core.require_registered()?;
        if target_author != me {
            bail!("only own messages can be deleted for everyone");
        }
        core.db.borrow().apply_remote_delete(&me, target_ts)?;
        queue(core, "delete", &thread, json!({"ts": own_timestamp(core), "target_ts": target_ts}), None)?;
        core.emit_message(id, false);
    } else {
        crate::deletes::delete_messages(core, &thread, &[(target_author, target_ts)], crate::chat_state::Origin::Local)?;
        return Ok(json!({"message_id": id}));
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
    if !refs.is_empty() && core.registered() {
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
    core.require_registered()?;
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
    crate::deletes::delete_thread(core, &thread, crate::chat_state::Origin::Local)?;
    Ok(json!({}))
}

pub fn thread_archive(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (thread, _) = thread_arg(cmd)?;
    let archived = cmd["archived"].as_bool().unwrap_or(true);
    let change = crate::chat_state::Change { archived: Some(archived), ..Default::default() };
    crate::chat_state::apply(core, &thread, change, crate::chat_state::Origin::Local)?;
    Ok(json!({}))
}

pub fn thread_mute(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (thread, _) = thread_arg(cmd)?;
    let until = cmd["until"].as_i64().unwrap_or(0);
    let change = crate::chat_state::Change { muted_until: Some(until), ..Default::default() };
    crate::chat_state::apply(core, &thread, change, crate::chat_state::Origin::Local)?;
    Ok(json!({}))
}

// ------------------------------------------------------------------------------------------------------- polls

/// Polls need clients that know them.
const POLL_PROTOCOL_VERSION: u32 = 8;

/// `poll_create {thread, question, options, multiple}`: a poll as a message of its own.
pub async fn poll_create(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    core.require_registered()?;
    let (thread, tref) = thread_arg(cmd)?;
    let question = s(cmd, "question").trim().to_owned();
    let options: Vec<String> = cmd["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| o.as_str().map(str::trim).filter(|o| !o.is_empty()).map(str::to_owned))
        .collect();
    if question.is_empty() || options.len() < 2 {
        bail!("invalid poll: a question and at least two options");
    }
    let multiple = cmd["multiple"].as_bool().unwrap_or(false);
    ensure_own_thread(core, &thread, &tref)?;
    let ts = own_timestamp(core);
    let poll = json!({"question": question, "multiple": multiple, "options": options});
    let id = {
        let db = core.db.borrow();
        db.insert_message(&NewMessage {
            thread: thread.clone(),
            author: db.self_aci().to_owned(),
            outgoing: true,
            ts,
            status: "pending".into(),
            body: question,
            kind: "text".into(),
            read: true,
            extra: json!({"poll": poll}),
            ..Default::default()
        })?
        .ok_or_else(|| anyhow!("duplicate timestamp"))?
    };
    queue(core, "poll", &thread, json!({"ts": ts, "poll": poll}), Some(id))?;
    core.emit_message(id, true);
    core.emit_thread(&thread);
    Ok(json!({"message_id": id, "ts": ts}))
}

/// `poll_vote {thread, target_author, target_ts, options}`: our vote (replaces the previous one; `[]` withdraws it).
pub async fn poll_vote(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    core.require_registered()?;
    let (thread, _) = thread_arg(cmd)?;
    let target_author = ids::parse_aci(s(cmd, "target_author"))?.to_string();
    let target_ts = cmd["target_ts"].as_i64().ok_or_else(|| anyhow!("missing target_ts"))?;
    let options: Vec<u32> =
        cmd["options"].as_array().into_iter().flatten().filter_map(|o| o.as_u64()?.try_into().ok()).collect();
    let (id, count) = {
        let db = core.db.borrow();
        let me = db.self_aci().to_owned();
        let (id, _) = db.find_message(&target_author, target_ts)?.ok_or_else(|| anyhow!("message not found"))?;
        let count = db.poll_vote_count(id, &me)? + 1;
        db.apply_poll_vote(&target_author, target_ts, &me, &options, count)?
            .ok_or_else(|| anyhow!("poll_ended"))?;
        (id, count)
    };
    let payload = json!({"ts": own_timestamp(core), "target_author": target_author, "target_ts": target_ts,
        "options": options, "count": count});
    queue(core, "poll_vote", &thread, payload, None)?;
    core.emit_message(id, false);
    Ok(json!({"message_id": id}))
}

/// `poll_end {thread, target_ts}`: ends one of our polls.
pub async fn poll_end(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    core.require_registered()?;
    let (thread, _) = thread_arg(cmd)?;
    let target_ts = cmd["target_ts"].as_i64().ok_or_else(|| anyhow!("missing target_ts"))?;
    let me = core.db.borrow().self_aci().to_owned();
    let (id, question) = core.db.borrow().end_poll(&me, target_ts)?.ok_or_else(|| anyhow!("message not found"))?;
    let ts = own_timestamp(core);
    queue(core, "poll_terminate", &thread, json!({"ts": ts, "target_ts": target_ts}), None)?;
    core.emit_message(id, false);
    let question: String = question.chars().filter(|c| *c != '\n').take(100).collect();
    crate::receive::system_entry(core, &thread, &me, true, ts, 0, &format!("poll_ended:{question}"));
    Ok(json!({"message_id": id}))
}

/// `view_once_open {message_id}`: view-once media was looked at. Its files go away; our other devices and (with
/// read receipts) the sender learn about it.
pub async fn view_once_open(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let id = cmd["message_id"].as_i64().ok_or_else(|| anyhow!("missing message_id"))?;
    let m = core.db.borrow().message_json(id)?.ok_or_else(|| anyhow!("message not found"))?;
    let (author, ts) = (m["author"].as_str().unwrap_or_default().to_owned(), m["ts"].as_i64().unwrap_or(0));
    if m["outgoing"].as_bool() == Some(true) || !m["view_once"].is_object() {
        bail!("not view-once media");
    }
    if crate::receive::view_once_viewed(core, &author, ts)?.is_some() && core.registered() {
        let receipt = crate::options::current(core).read_receipts;
        let thread = m["thread"].as_str().unwrap_or_default().to_owned();
        queue(core, "view_once_open", &thread, json!({"author": author, "ts": ts, "receipt": receipt}), None)?;
    }
    Ok(json!({"message_id": id}))
}

// ------------------------------------------------------------------------------------------------------ outbox

/// Sends queued items whenever woken while online; retries after reconnects. Gives up items whose time to be sent
/// has passed, also while offline.
pub async fn outbox_worker(core: Rc<Core>) {
    loop {
        let deadline = give_up_late(&core);
        // Retry only while online; `queue_empty` of the next connection wakes the worker anyway.
        let pending = core.online.get()
            && core.proof_required.borrow().is_none()
            && core.db.borrow().outbox_len().unwrap_or(0) > 0;
        // Periodic retry for items that failed while still online; else no timer (an idle core does not wake
        // up) unless an item has to be given up at a certain time.
        let until_deadline = deadline.map(|t| Duration::from_millis(u64::try_from(t - now_ms()).unwrap_or(0)));
        let wait = match (pending.then_some(RETRY_INTERVAL), until_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        match wait {
            Some(wait) => {
                let _ = tokio::time::timeout(wait, core.outbox_wake.notified()).await;
            }
            None => core.outbox_wake.notified().await,
        }
        if core.online.get() {
            flush_outbox(&core).await;
        }
    }
}

/// Payload field of a queued message: the time (ms) by which it must be sent, else it is given up.
const SEND_BY: &str = "send_by";

fn too_late(item: &OutboxItem, now: i64) -> bool {
    item.payload[SEND_BY].as_i64().is_some_and(|by| now > by)
}

/// Gives up the queued items that are too late. Returns the earliest time another one will be.
pub(crate) fn give_up_late(core: &Core) -> Option<i64> {
    let now = now_ms();
    let items = core.db.borrow().outbox_items().unwrap_or_default();
    let mut next: Option<i64> = None;
    for item in items {
        if too_late(&item, now) {
            give_up(core, &item, "too_late", true);
        } else if let Some(by) = item.payload[SEND_BY].as_i64() {
            next = Some(next.map_or(by, |n| n.min(by)));
        }
    }
    next.map(|t| t + 1)
}

/// Takes an item out of the queue unsent. A message of the user counts as failed, with a note in its chat
/// (`send_failed:<reason>`) unless `note` is false (the caller writes one for several).
fn give_up(core: &Core, item: &OutboxItem, reason: &str, note: bool) -> bool {
    let _ = core.db.borrow().outbox_done(item.id);
    let Some(id) = item.message_id.filter(|_| carries_message(item)) else { return false };
    warn!(kind = %item.kind, reason, "queued message given up");
    mark_status(core, id, "failed");
    if note {
        failure_note(core, &item.thread, reason);
    }
    true
}

/// Empties the queue without sending anything (the device can no longer send): messages of the user count as
/// failed, with one note per chat (`send_failed:<reason>`); receipts, reactions and the like are dropped.
pub(crate) fn give_up_all(core: &Core, reason: &str) {
    let items = core.db.borrow().outbox_items().unwrap_or_default();
    let mut threads: Vec<String> = Vec::new();
    let total = items.len();
    for item in &items {
        if give_up(core, item, reason, false) && !threads.contains(&item.thread) {
            threads.push(item.thread.clone());
        }
    }
    for thread in &threads {
        failure_note(core, thread, reason);
    }
    if total > 0 {
        info!(total, chats = threads.len(), reason, "outgoing queue given up");
    }
}

/// A note in a chat that something the user sent did not go out, and why (`send_failed:<reason>`).
pub(crate) fn failure_note(core: &Core, thread: &str, reason: &str) {
    let me = core.db.borrow().self_aci().to_owned();
    crate::receive::system_entry(core, thread, &me, true, own_timestamp(core), 0, &format!("send_failed:{reason}"));
}

const RETRY_INTERVAL: Duration = Duration::from_secs(60);

/// Deletes messages whose disappearing timer ran out (and stories after a day). A contact chat that is empty
/// then and has no state of its own goes as well: a story of someone without a chat leaves none behind.
pub async fn expiry_worker(core: Rc<Core>) {
    // Chats such stories left before.
    for t in core.db.borrow().drop_unused_contact_threads(None).unwrap_or_default() {
        core.emit.emit("thread_removed", json!({"thread": t}));
    }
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
            if core.db.borrow().drop_unused_contact_threads(Some(t)).is_ok_and(|d| !d.is_empty()) {
                core.emit.emit("thread_removed", json!({"thread": t}));
            } else {
                core.emit_thread(t);
            }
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
        if too_late(&item, now_ms()) {
            give_up(core, &item, "too_late", true);
            continue;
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
            send_to_contact(core, ServiceId::Aci(Aci::from(u)), receipt, now_ms() as u64).await?;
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
        // The server names the captcha "captcha" (older servers "recaptcha"); "pushChallenge" needs FCM.
        Failure::Proof { token, options } if options.iter().any(|o| o == "captcha" || o == "recaptcha") => {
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
        // Receipts and sync messages are nothing the user sent; their failure is only logged.
        if !matches!(item.kind.as_str(), "delivery" | "read" | "sync" | "sync_request") {
            core.emit_error("send", text);
        }
        true
    } else {
        false
    }
}

/// Whether the item's `message_id` is the message it sends (its status follows the item), not a message it
/// refers to (edits).
fn carries_message(item: &OutboxItem) -> bool {
    matches!(item.kind.as_str(), "message" | "expire_timer" | "poll")
}

fn mark_status(core: &Core, id: i64, status: &str) {
    let _ = core.db.borrow().set_status(id, status);
    core.emit_status(id);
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
    core.net()?.submit_recaptcha(&token, &captcha).await.map_err(|e| anyhow!("captcha rejected: {e}"))?;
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

/// Sends one content to a contact. Who wrote to our PNI gets the PNI signature with it, until a delivery receipt
/// shows that a content with it arrived.
pub(crate) async fn send_to_contact(core: &Rc<Core>, to: ServiceId, body: impl Into<ContentBody>, ts: u64) -> Result<()> {
    let pni_signature = matches!(to, ServiceId::Aci(_))
        && core.db.borrow().pni_signature_since(&ids::contact_key(&to)).unwrap_or(0) > 0;
    let result = core.net()?.send(to, body, ts, pni_signature).await;
    // A contact's primary device is always addressed, so "no messages" can only concern the copy for our own other
    // devices, sent after the contact got the message: the last of them was unlinked meanwhile. Retrying would
    // deliver the message twice.
    if result.as_ref().is_err_and(no_messages_to_send) {
        debug!("the message reached the contact; no other device of our own is left for the copy");
        return Ok(());
    }
    result
}

/// The library found no device to encrypt for (`NoMessagesToSend`).
pub(crate) fn no_messages_to_send(e: &anyhow::Error) -> bool {
    type PresageError = presage::Error<presage_store_sqlite::SqliteStoreError>;
    e.chain().any(|c| {
        matches!(c.downcast_ref::<PresageError>(),
            Some(PresageError::MessageSenderError(m)) if matches!(**m, MessageSenderError::NoMessagesToSend))
    })
}

/// Sends one content to a thread (contact, group or note to self).
async fn deliver(core: &Rc<Core>, thread: &str, body: ContentBody, ts: u64) -> Result<()> {
    let mut net = core.net()?;
    match ids::parse_thread(thread)? {
        ThreadRef::Contact(sid) => send_to_contact(core, sid, body, ts).await,
        ThreadRef::SelfNote => send_to_self(&mut net, body, ts).await,
        ThreadRef::Group(_) => net.send_to_group(&master_key(core, thread)?, body, ts).await,
    }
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
    core.net()?.upload_attachments(specs).await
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
    let mut net = core.net()?;
    send_to_self(&mut net, message.into(), now_ms() as u64).await
}

/// Sends to our own other devices. Without any (a primary device that has not linked one) there is nobody to
/// reach, which the library reports as `NoMessagesToSend`; that is success, not a failure to retry.
async fn send_to_self(net: &mut Net, body: ContentBody, ts: u64) -> Result<()> {
    let me = net.aci();
    let result = net.send(ServiceId::Aci(me), body, ts, false).await;
    if result.as_ref().is_err_and(no_messages_to_send) {
        debug!("no other devices of our own, nothing to send");
        return Ok(());
    }
    result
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
            dm.body_ranges = body_ranges(&p["ranges"]);
            if let (Some(a), Some(t)) = (p["quote"]["author"].as_str(), p["quote"]["ts"].as_i64()) {
                let aci = Uuid::parse_str(a)?;
                dm.quote = Some(data_message::Quote {
                    id: Some(t as u64),
                    author_aci: Some(aci.to_string()),
                    author_aci_binary: Some(aci.as_bytes().to_vec()),
                    text: p["quote"]["body"].as_str().map(str::to_owned),
                    body_ranges: body_ranges(&p["quote"]["ranges"]),
                    r#type: Some(data_message::quote::Type::Normal.into()),
                    ..Default::default()
                });
            }
            let mut files = item_attachments(core, item).await?;
            match p["sticker"].as_object() {
                Some(st) => {
                    let hex = |k: &str| hex::decode(st.get(k).and_then(Value::as_str).unwrap_or_default());
                    dm.sticker = Some(data_message::Sticker {
                        pack_id: Some(hex("pack_id")?),
                        pack_key: Some(hex("pack_key")?),
                        sticker_id: st.get("id").and_then(Value::as_u64).and_then(|i| u32::try_from(i).ok()),
                        emoji: st.get("emoji").and_then(Value::as_str).map(str::to_owned).filter(|e| !e.is_empty()),
                        data: files.pop(),
                    });
                }
                None => dm.attachments = files,
            }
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
            dm.body_ranges = body_ranges(&p["ranges"]);
            let em = EditMessage { target_sent_timestamp: p["target_ts"].as_i64().map(|t| t as u64), data_message: Some(dm) };
            deliver(core, &item.thread, ContentBody::EditMessage(em), ts).await
        }
        "delete" => {
            let mut dm = data_message_base(core, &item.thread, ts)?;
            dm.delete = Some(data_message::Delete { target_sent_timestamp: p["target_ts"].as_i64().map(|t| t as u64) });
            deliver(core, &item.thread, dm.into(), ts).await
        }
        "poll" => {
            let mut dm = data_message_base(core, &item.thread, ts)?;
            let poll = &p["poll"];
            dm.poll_create = Some(data_message::PollCreate {
                question: poll["question"].as_str().map(str::to_owned),
                allow_multiple: Some(poll["multiple"].as_bool().unwrap_or(false)),
                options: poll["options"].as_array().into_iter().flatten().filter_map(|o| o.as_str().map(str::to_owned)).collect(),
            });
            dm.required_protocol_version = Some(POLL_PROTOCOL_VERSION);
            deliver(core, &item.thread, dm.into(), ts).await
        }
        "poll_vote" => {
            let mut dm = data_message_base(core, &item.thread, ts)?;
            let target = Uuid::parse_str(p["target_author"].as_str().unwrap_or_default())?;
            dm.poll_vote = Some(data_message::PollVote {
                target_author_aci_binary: Some(target.as_bytes().to_vec()),
                target_sent_timestamp: p["target_ts"].as_u64(),
                option_indexes: p["options"].as_array().into_iter().flatten().filter_map(|o| o.as_u64()?.try_into().ok()).collect(),
                vote_count: p["count"].as_u64().and_then(|c| u32::try_from(c).ok()),
            });
            dm.required_protocol_version = Some(POLL_PROTOCOL_VERSION);
            deliver(core, &item.thread, dm.into(), ts).await
        }
        "poll_terminate" => {
            let mut dm = data_message_base(core, &item.thread, ts)?;
            dm.poll_terminate = Some(data_message::PollTerminate { target_sent_timestamp: p["target_ts"].as_u64() });
            dm.required_protocol_version = Some(POLL_PROTOCOL_VERSION);
            deliver(core, &item.thread, dm.into(), ts).await
        }
        "view_once_open" => send_view_once_open(core, p).await,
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

/// Opened view-once media: a viewed receipt to its sender (with read receipts on) and a sync message to our other
/// devices, which then remove it as well.
async fn send_view_once_open(core: &Rc<Core>, p: &Value) -> Result<()> {
    let author = Uuid::parse_str(p["author"].as_str().unwrap_or_default()).map_err(|_| anyhow!("permanent: bad author"))?;
    let ts = p["ts"].as_u64().unwrap_or(0);
    if p["receipt"].as_bool() == Some(true) {
        let receipt = ReceiptMessage { r#type: Some(receipt_message::Type::Viewed.into()), timestamp: vec![ts] };
        send_to_contact(core, ServiceId::Aci(Aci::from(author)), receipt, now_ms() as u64).await?;
    }
    let open = sync_message::ViewOnceOpen {
        sender_aci: Some(author.to_string()),
        sender_aci_binary: Some(author.as_bytes().to_vec()),
        timestamp: Some(ts),
    };
    send_sync(core, SyncMessage { content: Some(sync_message::Content::ViewOnceOpen(open)), ..Default::default() }).await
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
    let net = core.net()?;
    let me = net.aci();
    let now = now_ms() as u64;
    let receipts = p["receipts"].as_bool().unwrap_or(true);
    for (author, timestamps) in by_author.iter().filter(|_| receipts) {
        let Ok(u) = Uuid::parse_str(author) else { continue };
        if u == Uuid::from(me) {
            continue;
        }
        let receipt = ReceiptMessage { r#type: Some(receipt_message::Type::Read.into()), timestamp: timestamps.clone() };
        send_to_contact(core, ServiceId::Aci(Aci::from(u)), receipt, now).await?;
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

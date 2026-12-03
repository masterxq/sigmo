// SPDX-License-Identifier: AGPL-3.0-or-later
//! Call history: every call leaves exactly one message of kind `call` in its chat (`message.call`); the
//! messages of all chats form the call list (query `calls`). Results of the account's other devices arrive as
//! `SyncMessage.CallEvent`, deletions as `CallEvent` DELETE or `CallLogEvent`; ours go to them the same way.
//!
//! The result of a call follows Signal Desktop (`ts/util/callDisposition.preload.ts` and
//! `ts/types/CallDisposition.std.ts`, https://github.com/signalapp/Signal-Desktop, AGPL-3.0-only): a status
//! (pending, accepted, missed, declined) moves by local and remote events; only accepted and declined go to the
//! other devices, and only when they changed; a deleted call never comes back. On top Sigmo keeps what only
//! this device knows (the callee was busy, the connection failed) for the shown outcome.

use std::rc::Rc;

use anyhow::{bail, Result};
use presage::libsignal_service::proto::sync_message::{self, call_event, call_log_event};
use serde_json::{json, Value};
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::core::Core;
use crate::ids;
use crate::timeline::NewMessage;

/// Status of a call in the history (Desktop `DirectCallStatus` without `Deleted`, which is a tombstone here).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pending,
    Accepted,
    Missed,
    Declined,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Pending => "pending",
            Status::Accepted => "accepted",
            Status::Missed => "missed",
            Status::Declined => "declined",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pending" => Status::Pending,
            "accepted" => Status::Accepted,
            "missed" => Status::Missed,
            "declined" => Status::Declined,
            _ => return None,
        })
    }
}

/// What happened to a call (Desktop `LocalCallEvent` and `RemoteCallEvent`, without the deletions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The call began here (outgoing) or rings here (incoming).
    Started,
    Ringing,
    /// Accepted here, or on another device of ours.
    Accepted,
    Declined,
    /// We hung up: an incoming call before accepting it is declined, an outgoing one stays unanswered.
    Hangup,
    /// The other side hung up: an incoming call before accepting it is missed, an outgoing one declined.
    RemoteHangup,
    Missed,
    /// Another device of ours reports the call as accepted or not accepted.
    RemoteAccepted,
    RemoteNotAccepted,
}

/// Desktop `transitionDirectCallStatus`.
pub fn transition(prev: Option<Status>, event: Event, incoming: bool) -> Status {
    use Event as E;
    if matches!(event, E::Accepted | E::RemoteAccepted) {
        return Status::Accepted;
    }
    if prev == Some(Status::Accepted) {
        return Status::Accepted;
    }
    match event {
        E::RemoteNotAccepted if prev == Some(Status::Declined) => Status::Declined,
        E::RemoteNotAccepted | E::Missed => Status::Missed,
        E::Declined => Status::Declined,
        E::Hangup if incoming => Status::Declined,
        E::Hangup => Status::Missed,
        E::RemoteHangup if incoming => Status::Missed,
        E::RemoteHangup => Status::Declined,
        E::Started | E::Ringing => prev.unwrap_or(Status::Pending),
        E::Accepted | E::RemoteAccepted => unreachable!("handled above"),
    }
}

/// What only this device knows about an unanswered outgoing call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Detail {
    #[default]
    None,
    /// The callee was in another call.
    Busy,
    /// The call could not be set up.
    Failed,
}

/// `message.call.outcome`: accepted, declined, missed (incoming, not answered), busy, unanswered (outgoing, not
/// answered), failed (outgoing, no connection).
pub fn outcome(status: Status, incoming: bool, detail: Detail) -> &'static str {
    match status {
        Status::Accepted => "accepted",
        Status::Declined => "declined",
        Status::Pending | Status::Missed if incoming => "missed",
        Status::Pending | Status::Missed => match detail {
            Detail::Busy => "busy",
            Detail::Failed => "failed",
            Detail::None => "unanswered",
        },
    }
}

/// A 1:1 call as the history needs it.
#[derive(Debug, Clone)]
pub struct Call {
    pub call_id: u64,
    /// ACI of the other person.
    pub peer: String,
    pub incoming: bool,
    pub video: bool,
    /// When the call began (ms).
    pub ts: i64,
}

impl Call {
    pub fn thread(&self) -> String {
        ids::contact_thread(&self.peer)
    }
}

/// Applies an event of this device: creates the call's message or updates it, and tells the other devices when
/// the status changed to one they learn about. `duration_ms`: length of the conversation, once it ended.
pub fn local_event(core: &Rc<Core>, call: &Call, event: Event, detail: Detail, duration_ms: Option<i64>) {
    match apply(core, call, event, detail, duration_ms) {
        Ok(Some((prev, now))) if prev != Some(now) => {
            if let Some(e) = sync_event_of(now) {
                queue_call_event(core, call, e);
            }
        }
        Ok(_) => {}
        Err(e) => warn!(call_id = call.call_id, error = %e, "cannot record the call"),
    }
}

/// Status as sent to the other devices (Desktop `statusToProto`): missed and pending stay here.
fn sync_event_of(status: Status) -> Option<call_event::Event> {
    match status {
        Status::Accepted => Some(call_event::Event::Accepted),
        Status::Declined => Some(call_event::Event::NotAccepted),
        Status::Missed | Status::Pending => None,
    }
}

/// Writes the event into the call's message. Returns the status before (None: new) and after, or None when
/// the call was deleted from the history.
fn apply(core: &Core, call: &Call, event: Event, detail: Detail, duration_ms: Option<i64>) -> Result<Option<(Option<Status>, Status)>> {
    let call_id = call.call_id.to_string();
    let db = core.db.borrow();
    if db.call_deleted(&call_id)? {
        debug!(call_id = call.call_id, "call was deleted from the history");
        return Ok(None);
    }
    let thread = call.thread();
    let row = db.call_message(&call_id)?;
    // A call message belongs to the chat of its peer; an event naming another chat is not about this call.
    if row.as_ref().is_some_and(|r| r.thread != thread) {
        bail!("call id of another chat");
    }
    let prev = row.as_ref().and_then(|r| Status::parse(r.call["_status"].as_str().unwrap_or_default()));
    let status = transition(prev, event, call.incoming);
    let prev_detail = match row.as_ref().map(|r| r.call["outcome"].as_str().unwrap_or_default()) {
        Some("busy") => Detail::Busy,
        Some("failed") => Detail::Failed,
        _ => Detail::None,
    };
    let detail = if detail == Detail::None { prev_detail } else { detail };
    let duration = duration_ms.or_else(|| row.as_ref().and_then(|r| r.call["duration_ms"].as_i64())).unwrap_or(0);
    let value = json!({
        "call_id": call_id,
        "direction": if call.incoming { "incoming" } else { "outgoing" },
        "video": call.video,
        "outcome": outcome(status, call.incoming, detail),
        "duration_ms": duration,
        "group": false,
        "_status": status.as_str(),
    });
    match row {
        Some(r) => {
            if r.call == value {
                return Ok(Some((prev, status)));
            }
            db.set_call(r.id, &value)?;
            drop(db);
            core.emit_message(r.id, false);
        }
        None => {
            db.ensure_thread_of(&thread)?;
            let me = db.self_aci().to_owned();
            let author = if call.incoming { call.peer.clone() } else { me };
            // (author, ts) identifies a message; another message of the same moment keeps its place.
            let mut ts = call.ts;
            while db.find_message(&author, ts)?.is_some() {
                ts += 1;
            }
            let msg = NewMessage {
                thread: thread.clone(),
                author,
                outgoing: !call.incoming,
                ts,
                ts_server: 0,
                status: if call.incoming { "received" } else { "sent" }.into(),
                kind: "call".into(),
                read: true,
                extra: json!({ "call": value }),
                ..Default::default()
            };
            let id = db.insert_message(&msg)?;
            drop(db);
            if let Some(id) = id {
                info!(call_id = call.call_id, thread = %thread, "call recorded");
                core.emit_message(id, true);
                core.emit_thread(&thread);
            }
        }
    }
    Ok(Some((prev, status)))
}

/// Queues a `CallEvent` about the call to our other devices.
fn queue_call_event(core: &Core, call: &Call, event: call_event::Event) {
    let Ok(peer) = Uuid::parse_str(&call.peer) else { return };
    let ce = sync_message::CallEvent {
        conversation_id: Some(peer.as_bytes().to_vec()),
        call_id: Some(call.call_id),
        timestamp: Some(call.ts as u64),
        r#type: Some(if call.video { call_event::Type::VideoCall } else { call_event::Type::AudioCall }.into()),
        direction: Some(
            if call.incoming { call_event::Direction::Incoming } else { call_event::Direction::Outgoing }.into(),
        ),
        event: Some(event.into()),
    };
    debug!(call_id = call.call_id, event = ?event, "call event to our other devices");
    if let Err(e) = crate::send::queue_sync(core, sync_message::Content::CallEvent(ce)) {
        warn!(error = %e, "cannot queue a call event");
    }
}

/// A `CallEvent` from another device of ours: its result of a call, or the call deleted there.
pub fn remote_event(core: &Rc<Core>, ce: &sync_message::CallEvent) {
    let kind = ce.r#type();
    if !matches!(kind, call_event::Type::AudioCall | call_event::Type::VideoCall) {
        debug!(kind = ?kind, "call event of a group or link call not handled");
        return;
    }
    let peer = ce.conversation_id.as_deref().and_then(|b| Uuid::from_slice(b).ok());
    let (Some(peer), Some(call_id)) = (peer, ce.call_id) else {
        debug!("call event without peer or call id");
        return;
    };
    let event = match ce.event() {
        call_event::Event::Accepted => Event::RemoteAccepted,
        call_event::Event::NotAccepted => Event::RemoteNotAccepted,
        call_event::Event::Delete => {
            delete_and_announce(core, Some(&[call_id.to_string()]), None, None);
            return;
        }
        other => {
            debug!(event = ?other, "call event not handled");
            return;
        }
    };
    let incoming = match ce.direction() {
        call_event::Direction::Incoming => true,
        call_event::Direction::Outgoing => false,
        call_event::Direction::UnknownDirection => {
            debug!("call event without direction");
            return;
        }
    };
    let call = Call {
        call_id,
        peer: peer.to_string(),
        incoming,
        video: kind == call_event::Type::VideoCall,
        ts: ce.timestamp.map(|t| t as i64).unwrap_or_else(crate::timeline::now_ms),
    };
    debug!(call_id, event = ?event, "call event from another device");
    if let Err(e) = apply(core, &call, event, Detail::None, None) {
        warn!(call_id, error = %e, "cannot apply a call event");
    }
}

/// A `CallLogEvent` from another device of ours: the history was cleared (all of it or one chat's) up to a time.
/// Marking calls as read is not tracked here.
pub fn remote_log_event(core: &Rc<Core>, le: &sync_message::CallLogEvent) {
    let up_to = le.timestamp.map(|t| t as i64);
    match le.r#type() {
        call_log_event::Type::Clear => {
            let removed = delete_and_announce(core, None, None, up_to);
            info!(removed, "call history cleared on another device");
        }
        call_log_event::Type::ClearInConversation => {
            let peer = le.conversation_id.as_deref().and_then(|b| Uuid::from_slice(b).ok());
            match peer {
                Some(peer) => {
                    delete_and_announce(core, None, Some(&ids::contact_thread(&peer.to_string())), up_to);
                }
                None => debug!("clearing the calls of a group or link not handled"),
            }
        }
        other => debug!(kind = ?other, "call log event not handled"),
    }
}

/// Deletes call messages and announces it (`message_removed`, `thread_updated`).
fn delete_and_announce(core: &Core, ids: Option<&[String]>, thread: Option<&str>, up_to: Option<i64>) -> usize {
    let removed = match core.db.borrow().delete_calls(ids, thread, up_to) {
        Ok(r) => r,
        Err(e) => {
            warn!(error = %e, "cannot delete calls");
            return 0;
        }
    };
    let mut threads: Vec<&str> = Vec::new();
    for (id, t) in &removed {
        core.emit.emit("message_removed", json!({"thread": t, "id": id}));
        if !threads.contains(&t.as_str()) {
            threads.push(t);
        }
    }
    for t in threads {
        core.emit_thread(t);
    }
    removed.len()
}

/// `call_log_delete {call_ids}`: removes calls from the history here and on the other devices.
pub fn delete(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let call_ids: Vec<String> = cmd["call_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned).or_else(|| v.as_u64().map(|n| n.to_string())))
        .collect();
    let mut calls = Vec::new();
    for id in &call_ids {
        let Ok(n) = id.parse::<u64>() else { bail!("invalid call id: {id}") };
        if let Some(row) = core.db.borrow().call_message(id)? {
            calls.push((n, row));
        }
    }
    let removed = delete_and_announce(core, Some(&call_ids), None, None);
    for (call_id, row) in calls {
        let incoming = row.call["direction"] == "incoming";
        let peer = row.thread.strip_prefix("c:").unwrap_or_default().to_owned();
        let call = Call { call_id, peer, incoming, video: row.call["video"].as_bool().unwrap_or(false), ts: row.ts };
        queue_call_event(core, &call, call_event::Event::Delete);
    }
    Ok(json!({"removed": removed}))
}

/// `call_log_clear`: removes the whole history here and on the other devices.
pub fn clear(core: &Rc<Core>) -> Result<Value> {
    let newest = core.db.borrow().newest_call()?;
    let Some((call_id, ts, thread)) = newest else { return Ok(json!({"removed": 0})) };
    let removed = delete_and_announce(core, None, None, Some(ts));
    let le = sync_message::CallLogEvent {
        r#type: Some(call_log_event::Type::Clear.into()),
        timestamp: Some(ts as u64),
        conversation_id: thread.strip_prefix("c:").and_then(|a| Uuid::parse_str(a).ok()).map(|u| u.as_bytes().to_vec()),
        call_id: call_id.parse().ok(),
    };
    info!(removed, "call history cleared");
    crate::send::queue_sync(core, sync_message::Content::CallLogEvent(le))?;
    Ok(json!({"removed": removed}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_transitions_follow_desktop() {
        use Event as E;
        use Status as S;
        // Incoming: ringing, then hung up by us = declined, by the caller = missed.
        assert_eq!(transition(None, E::Ringing, true), S::Pending);
        assert_eq!(transition(Some(S::Pending), E::Hangup, true), S::Declined);
        assert_eq!(transition(Some(S::Pending), E::RemoteHangup, true), S::Missed);
        // Outgoing: our hangup before an answer = unanswered (missed), the callee's = declined.
        assert_eq!(transition(Some(S::Pending), E::Hangup, false), S::Missed);
        assert_eq!(transition(Some(S::Pending), E::RemoteHangup, false), S::Declined);
        // Accepted stays accepted, whatever ends the call.
        for e in [E::Hangup, E::RemoteHangup, E::Missed, E::Declined, E::RemoteNotAccepted] {
            assert_eq!(transition(Some(S::Accepted), e, true), S::Accepted, "{e:?}");
        }
        // Another device: accepted wins, not accepted keeps a decline and is missed otherwise.
        assert_eq!(transition(Some(S::Missed), E::RemoteAccepted, true), S::Accepted);
        assert_eq!(transition(Some(S::Declined), E::RemoteNotAccepted, true), S::Declined);
        assert_eq!(transition(Some(S::Pending), E::RemoteNotAccepted, true), S::Missed);
        assert_eq!(transition(None, E::RemoteNotAccepted, false), S::Missed);
        // Started does not reset a known status.
        assert_eq!(transition(Some(S::Missed), E::Started, true), S::Missed);
    }

    #[test]
    fn outcomes() {
        assert_eq!(outcome(Status::Pending, true, Detail::None), "missed");
        assert_eq!(outcome(Status::Pending, false, Detail::None), "unanswered");
        assert_eq!(outcome(Status::Missed, false, Detail::Busy), "busy");
        assert_eq!(outcome(Status::Missed, false, Detail::Failed), "failed");
        assert_eq!(outcome(Status::Missed, true, Detail::Failed), "missed");
        assert_eq!(outcome(Status::Declined, false, Detail::Busy), "declined");
        assert_eq!(outcome(Status::Accepted, false, Detail::Failed), "accepted");
        assert_eq!(sync_event_of(Status::Missed), None);
        assert_eq!(sync_event_of(Status::Declined), Some(call_event::Event::NotAccepted));
    }
}

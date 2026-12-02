// SPDX-License-Identifier: AGPL-3.0-or-later
//! Deleting "for me", shared with the account's other devices (`SyncMessage.DeleteForMe`), and the answers to
//! message requests given on another device (`SyncMessage.MessageRequestResponse`).
//!
//! A deletion goes through `delete_messages` or `delete_thread`, whether it was made here or on another device:
//! stored and announced the same way (`message_removed`, `thread_updated`, `thread_removed`, `unread_total`,
//! `notify_clear`). A deleted chat stays hidden until a message shows up in it again.
//! Made here, it is also queued as sync message to the other devices. Messages are addressed as Signal does,
//! by author and sent time; a chat by contact ACI or group id.

use std::rc::Rc;

use anyhow::Result;
use presage::libsignal_service::proto::sync_message::{self, delete_for_me, message_request_response};
use presage::libsignal_service::proto::{
    addressable_message, conversation_identifier, AddressableMessage, ConversationIdentifier,
};
use rusqlite::params;
use serde_json::json;
use tracing::{debug, info, warn};

use crate::chat_state::{self, Change, Origin};
use crate::core::Core;
use crate::ids::{self, ThreadRef};

/// Messages listed when a whole chat is deleted, so that the other devices delete up to the same point.
const RECENT: i64 = 5;

/// Deletes messages (author ACI, sent time) of `thread`. Returns how many were found.
pub fn delete_messages(core: &Rc<Core>, thread: &str, targets: &[(String, i64)], origin: Origin) -> Result<usize> {
    let mut removed = Vec::new();
    {
        let db = core.db.borrow();
        for (author, ts) in targets {
            if let Some((id, _)) = db.find_message(author, *ts)? {
                if db.message_thread(id)?.as_deref() == Some(thread) {
                    db.delete_local(id)?;
                    removed.push(id);
                }
            }
        }
    }
    for id in &removed {
        core.emit.emit("message_removed", json!({"thread": thread, "id": id}));
    }
    if !removed.is_empty() {
        core.emit_thread(thread);
        core.emit_unread_total();
        // A notification may show what is gone now.
        if core.db.borrow().thread_json(thread)?.is_some_and(|t| t["unread"] == 0) {
            core.emit.emit("notify_clear", json!({"thread": thread}));
        }
    }
    if origin == Origin::Local && core.registered() && !targets.is_empty() {
        let delete = delete_for_me::MessageDeletes {
            conversation: Some(conversation(core, thread)?),
            messages: targets.iter().map(|(a, ts)| addressable(a, *ts)).collect(),
        };
        queue(core, sync_message::DeleteForMe { message_deletes: vec![delete], ..Default::default() })?;
    }
    Ok(removed.len())
}

/// Deletes a chat with its history. Made here, the other devices learn the newest messages it had, so they
/// delete up to the same point (or, for a chat without messages they could know, only a chat of that kind).
pub fn delete_thread(core: &Rc<Core>, thread: &str, origin: Origin) -> Result<()> {
    let (recent, recent_lasting) = {
        let db = core.db.borrow();
        (recent_messages(&db, thread, false)?, recent_messages(&db, thread, true)?)
    };
    core.db.borrow().remove_thread(thread)?;
    core.emit.emit("thread_removed", json!({"thread": thread}));
    core.emit.emit("notify_clear", json!({"thread": thread}));
    core.emit_unread_total();
    if origin == Origin::Local && core.registered() {
        let c = Some(conversation(core, thread)?);
        let sync = if recent.is_empty() {
            sync_message::DeleteForMe {
                local_only_conversation_deletes: vec![delete_for_me::LocalOnlyConversationDelete { conversation: c }],
                ..Default::default()
            }
        } else {
            sync_message::DeleteForMe {
                conversation_deletes: vec![delete_for_me::ConversationDelete {
                    conversation: c,
                    most_recent_messages: recent.iter().map(|(a, ts)| addressable(a, *ts)).collect(),
                    most_recent_non_expiring_messages: recent_lasting.iter().map(|(a, ts)| addressable(a, *ts)).collect(),
                    is_full_delete: Some(true),
                }],
                ..Default::default()
            }
        };
        queue(core, sync)?;
    }
    Ok(())
}

/// A deletion made on another device.
pub fn apply_sync(core: &Rc<Core>, d: &sync_message::DeleteForMe) {
    for m in &d.message_deletes {
        let Some(thread) = m.conversation.as_ref().and_then(|c| thread_of(core, c)) else { continue };
        let targets: Vec<(String, i64)> = m.messages.iter().filter_map(|a| target(core, a)).collect();
        match delete_messages(core, &thread, &targets, Origin::Remote) {
            Ok(n) => debug!(%thread, listed = targets.len(), deleted = n, "messages deleted on another device"),
            Err(e) => warn!(%thread, error = %e, "cannot delete messages"),
        }
    }
    for c in &d.conversation_deletes {
        let Some(thread) = c.conversation.as_ref().and_then(|c| thread_of(core, c)) else { continue };
        if let Err(e) = conversation_deleted(core, &thread, c) {
            warn!(%thread, error = %e, "cannot delete a chat deleted on another device");
        }
    }
    for c in &d.local_only_conversation_deletes {
        let Some(thread) = c.conversation.as_ref().and_then(|c| thread_of(core, c)) else { continue };
        // Only a chat without messages the other devices know (only local entries) goes.
        if shown(core, &thread) && recent_messages(&core.db.borrow(), &thread, false).is_ok_and(|r| r.is_empty()) {
            if let Err(e) = delete_thread(core, &thread, Origin::Remote) {
                warn!(%thread, error = %e, "cannot delete a chat deleted on another device");
            }
        }
    }
    if !d.attachment_deletes.is_empty() {
        debug!(count = d.attachment_deletes.len(), "attachment deletions from another device not handled");
    }
}

/// A whole chat deleted on another device: everything up to the newest listed message that exists here goes;
/// a chat that keeps nothing newer is removed. A chat with none of the listed messages is removed only when it
/// has no message the other device could have listed.
fn conversation_deleted(core: &Rc<Core>, thread: &str, c: &delete_for_me::ConversationDelete) -> Result<()> {
    if !shown(core, thread) {
        return Ok(());
    }
    let newest = |list: &[AddressableMessage]| -> Result<Option<i64>> {
        let db = core.db.borrow();
        let mut newest = None;
        for a in list {
            let Some((author, ts)) = target(core, a) else { continue };
            if let Some((id, _)) = db.find_message(&author, ts)? {
                if db.message_thread(id)?.as_deref() == Some(thread) {
                    newest = newest.max(Some(ts));
                }
            }
        }
        Ok(newest)
    };
    let up_to = match newest(&c.most_recent_messages)? {
        Some(ts) => Some(ts),
        None => newest(&c.most_recent_non_expiring_messages)?,
    };
    let Some(up_to) = up_to else {
        if recent_messages(&core.db.borrow(), thread, false)?.is_empty() {
            delete_thread(core, thread, Origin::Remote)?;
        } else {
            info!(%thread, "chat deleted on another device has none of its messages here, kept");
        }
        return Ok(());
    };
    let ids: Vec<i64> = {
        let db = core.db.borrow();
        let mut stmt = db.conn().prepare("SELECT id FROM messages WHERE thread = ?1 AND ts <= ?2")?;
        let ids = stmt.query_map(params![thread, up_to], |r| r.get(0))?.collect::<Result<Vec<_>, _>>()?;
        ids
    };
    let remaining: i64 = core.db.borrow().conn().query_row(
        "SELECT count(*) FROM messages WHERE thread = ?1 AND ts > ?2",
        params![thread, up_to],
        |r| r.get(0),
    )?;
    if remaining == 0 {
        return delete_thread(core, thread, Origin::Remote);
    }
    for id in &ids {
        core.db.borrow().delete_local(*id)?;
        core.emit.emit("message_removed", json!({"thread": thread, "id": id}));
    }
    core.emit_thread(thread);
    core.emit_unread_total();
    Ok(())
}

/// The answer to a message request given on another device: block and/or delete the chat.
pub fn apply_request_response(core: &Rc<Core>, r: &sync_message::MessageRequestResponse) {
    use message_request_response::Type;
    let thread = if let Some(g) = r.group_id.as_ref().filter(|g| !g.is_empty()) {
        format!("g:{}", hex::encode(g))
    } else if let Some(aci) = ids::aci_of(r.thread_aci.as_deref(), r.thread_aci_binary.as_deref()) {
        ids::contact_thread(&aci)
    } else {
        return;
    };
    let (block, delete) = match r.r#type() {
        Type::Block | Type::BlockAndSpam => (true, false),
        Type::BlockAndDelete => (true, true),
        Type::Delete => (false, true),
        Type::Accept | Type::Spam | Type::Unknown => (false, false),
    };
    debug!(%thread, kind = ?r.r#type(), "message request answered on another device");
    if block {
        let change = Change { blocked: Some(true), ..Default::default() };
        if let Err(e) = chat_state::apply(core, &thread, change, Origin::Remote) {
            warn!(%thread, error = %e, "cannot block");
        }
    }
    if delete && shown(core, &thread) {
        if let Err(e) = delete_thread(core, &thread, Origin::Remote) {
            warn!(%thread, error = %e, "cannot delete a chat");
        }
    }
}

// ------------------------------------------------------------------------------------------------- helpers

/// The chat exists and was not deleted already.
fn shown(core: &Core, thread: &str) -> bool {
    let db = core.db.borrow();
    db.thread_exists(thread).unwrap_or(false) && !db.thread_removed(thread).unwrap_or(true)
}

fn queue(core: &Core, d: sync_message::DeleteForMe) -> Result<()> {
    crate::send::queue_sync(core, sync_message::Content::DeleteForMe(d))
}

/// The newest messages of a chat that other devices can know (not local entries), newest first; `lasting`: only
/// those without disappearing timer.
fn recent_messages(db: &crate::timeline::Timeline, thread: &str, lasting: bool) -> Result<Vec<(String, i64)>> {
    let sql = format!(
        "SELECT author, ts FROM messages WHERE thread = ?1 AND kind NOT IN ('system', 'call') {}
         ORDER BY ts DESC, id DESC LIMIT ?2",
        if lasting { "AND expires_in = 0" } else { "" }
    );
    let mut stmt = db.conn().prepare(&sql)?;
    let rows = stmt.query_map(params![thread, RECENT], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn addressable(author: &str, ts: i64) -> AddressableMessage {
    AddressableMessage {
        author: Some(addressable_message::Author::AuthorServiceId(author.to_owned())),
        sent_timestamp: Some(ts as u64),
    }
}

/// (author ACI, sent time) of an addressed message.
fn target(core: &Core, a: &AddressableMessage) -> Option<(String, i64)> {
    use addressable_message::Author;
    let author = match a.author.as_ref()? {
        Author::AuthorServiceId(s) => ids::aci_of(Some(s), None)?,
        Author::AuthorServiceIdBinary(b) => ids::aci_of(None, Some(b))?,
        Author::AuthorE164(n) => core.db.borrow().contact_by_number(n).ok().flatten()?,
    };
    Some((author, a.sent_timestamp? as i64))
}

fn conversation(core: &Core, thread: &str) -> Result<ConversationIdentifier> {
    use conversation_identifier::Identifier;
    let id = match ids::parse_thread(thread)? {
        ThreadRef::Contact(sid) => Identifier::ThreadServiceId(sid.service_id_string()),
        ThreadRef::Group(hex_id) => Identifier::ThreadGroupId(hex::decode(hex_id)?),
        ThreadRef::SelfNote => Identifier::ThreadServiceId(core.db.borrow().self_aci().to_owned()),
    };
    Ok(ConversationIdentifier { identifier: Some(id) })
}

fn thread_of(core: &Core, c: &ConversationIdentifier) -> Option<String> {
    use conversation_identifier::Identifier;
    let aci = match c.identifier.as_ref()? {
        Identifier::ThreadGroupId(g) => return Some(format!("g:{}", hex::encode(g))),
        Identifier::ThreadServiceId(s) => ids::aci_of(Some(s), None)?,
        Identifier::ThreadServiceIdBinary(b) => ids::aci_of(None, Some(b))?,
        Identifier::ThreadE164(n) => core.db.borrow().contact_by_number(n).ok().flatten()?,
    };
    Some(if aci == core.db.borrow().self_aci() { ids::SELF_THREAD.to_owned() } else { ids::contact_thread(&aci) })
}

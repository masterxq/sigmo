// SPDX-License-Identifier: AGPL-3.0-or-later
//! Chat state shared with the account's other devices: muted, archived, blocked.
//!
//! Every change goes through `apply`, whether it comes from a command here or from another device (storage
//! service records, the block list sync, message request answers): it is stored, announced the same way
//! (`thread_updated`, `unread_total` for mutes, `contacts_changed` for blocked people, `notify_clear` when the chat
//! is muted or blocked now, so that its notification goes) and, when made here, noted
//! for the storage service, which writes it to the other devices (`crate::storage`). A change from another
//! device does not overwrite a change made here that is not written yet.

use std::rc::Rc;

use anyhow::{bail, Result};
use serde_json::json;
use tracing::debug;

use crate::core::Core;
use crate::ids::{self, ThreadRef};
use crate::storage::{self, Field};
use crate::timeline::ThreadField;

/// Where a change comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// A command on this device: written to the storage service.
    Local,
    /// Another device of the account.
    Remote,
}

/// Fields to change (`None`: leave as it is).
#[derive(Debug, Clone, Copy, Default)]
pub struct Change {
    /// 0 = off, -1 = always, else until this time (ms).
    pub muted_until: Option<i64>,
    pub archived: Option<bool>,
    pub blocked: Option<bool>,
}

/// Applies `change` to `thread` (`c:` contact, `g:` group, `n:self`). Muting and archiving need the chat to
/// exist (a chat created later takes its state from the storage service record); blocking a contact works
/// without a chat. Returns whether anything changed.
pub fn apply(core: &Rc<Core>, thread: &str, change: Change, origin: Origin) -> Result<bool> {
    let tref = ids::parse_thread(thread)?;
    let mut changed = Vec::new();
    let mut contact_blocked = false;
    {
        let db = core.db.borrow();
        let exists = db.thread_exists(thread)?;
        if origin == Origin::Local && !exists && (change.muted_until.is_some() || change.archived.is_some()) {
            bail!("not_found");
        }
        let current = storage::local_state(&db, thread)?;
        let wanted = |f: Field| origin == Origin::Local || !storage::is_pending(&db, thread, f);
        if let Some(m) = change.muted_until {
            if exists && wanted(Field::Muted) && m != current.muted_until {
                db.set_thread_field(thread, ThreadField::Muted, m.into())?;
                changed.push(Field::Muted);
            }
        }
        if let Some(a) = change.archived {
            if exists && wanted(Field::Archived) && a != current.archived {
                db.set_thread_field(thread, ThreadField::Archived, i64::from(a).into())?;
                changed.push(Field::Archived);
            }
        }
        if let Some(b) = change.blocked {
            if wanted(Field::Blocked) && b != current.blocked {
                match &tref {
                    ThreadRef::Contact(sid) => {
                        let aci = crate::ids::contact_key(sid);
                        db.set_contact_blocked(&aci, b)?;
                        db.refresh_contact_thread_title(&aci)?;
                        contact_blocked = true;
                        changed.push(Field::Blocked);
                    }
                    ThreadRef::Group(_) if exists => {
                        db.set_thread_field(thread, ThreadField::Blocked, i64::from(b).into())?;
                        changed.push(Field::Blocked);
                    }
                    ThreadRef::Group(_) if origin == Origin::Local => bail!("unknown group: {thread}"),
                    _ => {}
                }
            }
        }
        if changed.is_empty() {
            return Ok(false);
        }
        if origin == Origin::Local {
            storage::mark_pending(&db, thread, &changed)?;
        }
    }
    let silenced = {
        let db = core.db.borrow();
        let muted = changed.contains(&Field::Muted) && db.thread_muted(thread, crate::timeline::now_ms()).unwrap_or(false);
        let blocked = changed.contains(&Field::Blocked) && storage::local_state(&db, thread).is_ok_and(|s| s.blocked);
        muted || blocked
    };
    let names: Vec<&str> = changed.iter().map(|f| f.name()).collect();
    debug!(%thread, fields = ?names, ?origin, "chat state changed");
    core.emit_thread(thread);
    if changed.contains(&Field::Muted) {
        core.emit_unread_total();
    }
    if contact_blocked {
        core.emit.emit("contacts_changed", json!({}));
    }
    if silenced {
        core.emit.emit("notify_clear", json!({"thread": thread}));
    }
    if origin == Origin::Local {
        storage::schedule_write(core);
    }
    Ok(true)
}

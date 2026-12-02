// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the account's other devices and the storage service have handed over, with progress.
//!
//! Phases (`what`): `contacts` (contact sync from the primary device), `groups` (storage service: groups and
//! the contact records with names and profile keys), `blocked` and `config` (block list and settings from the
//! primary device), `queue` (fetching the server's message queue on the current connection). Each phase has a
//! state `requested`/`running`/`done`/`failed`, stored in `kv` as `sync.<what>` and announced as event `sync`.
//! The message history of the primary device is never transferred (no link-and-sync support).
//!
//! Requests to the primary device go through the outbox (sent after `queue_empty`, retried); the storage
//! service is read in the background. Nothing here runs on the start path.

use std::rc::Rc;

use anyhow::{bail, Result};
use presage::model::contacts::Contact;
use rusqlite::Connection;
use serde_json::{json, Value};
use tracing::{info, warn};

use crate::core::Core;
use crate::timeline::now_ms;

pub const PHASES: [&str; 5] = ["contacts", "groups", "blocked", "config", "queue"];

/// A request to the primary device that got no answer is repeated after this long.
const REQUEST_RETRY_MS: i64 = 60 * 60 * 1000;
/// A failed storage service read is repeated after this long (on the next `queue_empty`).
const STORAGE_RETRY_MS: i64 = 10 * 60 * 1000;

fn key(what: &str) -> String {
    format!("sync.{what}")
}

/// A new registration of this device: the phases of the old one do not count.
pub(crate) fn forget_phases(db: &crate::timeline::Timeline) -> anyhow::Result<()> {
    db.conn().execute("DELETE FROM kv WHERE k LIKE 'sync.%'", [])?;
    Ok(())
}

fn read(conn: &Connection, what: &str) -> Value {
    crate::timeline::kv_get(conn, &key(what))
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_else(|| json!({"state": "none", "at": 0}))
}

/// Answer of the query `sync_state`.
pub fn state_json(conn: &Connection) -> Value {
    let mut out = serde_json::Map::new();
    for what in PHASES {
        out.insert(what.to_owned(), read(conn, what));
    }
    out.insert("history".into(), json!("unsupported"));
    Value::Object(out)
}

fn phase(core: &Core, what: &str) -> (String, i64) {
    let v = read(core.db.borrow().conn(), what);
    (v["state"].as_str().unwrap_or("none").to_owned(), v["at"].as_i64().unwrap_or(0))
}

/// Records a phase and emits `sync {what, state, count?, error?, at}`.
pub fn set(core: &Core, what: &str, state: &str, count: Option<usize>, error: Option<&str>) {
    let mut v = json!({"what": what, "state": state, "at": now_ms()});
    if let Some(n) = count {
        v["count"] = json!(n);
    }
    if let Some(e) = error {
        v["error"] = json!(e);
    }
    info!(what, state, count, error, "sync phase");
    if let Err(e) = core.db.borrow().kv_set(&key(what), &v.to_string()) {
        warn!(what, error = %e, "cannot store sync state");
    }
    core.emit.emit("sync", v);
}

fn is_secondary(core: &Core) -> bool {
    core.db.borrow().kv_get("primary").ok().flatten().as_deref() == Some("0")
}

/// On the primary device: a linked device asks for contacts, block list or settings (after linking, or on
/// `request_sync` there). The keys are answered by presage.
pub fn answer_request(core: &Rc<Core>, kind: presage::libsignal_service::proto::sync_message::request::Type) {
    use presage::libsignal_service::proto::sync_message::request::Type;
    if is_secondary(core) {
        return;
    }
    let result = match kind {
        Type::Blocked => crate::profile::queue_block_list(core),
        Type::Configuration => crate::options::queue_config_sync(core),
        Type::Contacts => {
            send_contacts(core);
            Ok(())
        }
        _ => Ok(()),
    };
    if let Err(e) = result {
        warn!(error = %e, ?kind, "cannot answer a sync request");
    }
}

/// The contact sync (an attachment with all contacts) in the background.
fn send_contacts(core: &Rc<Core>) {
    use presage::libsignal_service::sender::ContactDetails;
    let rows = match crate::timeline::contacts_for_sync(core.db.borrow().conn()) {
        Ok(rows) => rows,
        Err(e) => return warn!(error = %e, "cannot list contacts for the contact sync"),
    };
    let contacts: Vec<ContactDetails> = rows
        .into_iter()
        .filter_map(|(aci, number, name, timer, version)| {
            let uuid = uuid::Uuid::parse_str(&aci).ok()?;
            Some(ContactDetails {
                number: Some(number).filter(|n| !n.is_empty()),
                aci: Some(aci),
                aci_binary: Some(uuid.into_bytes().to_vec()),
                name: Some(name).filter(|n| !n.is_empty()),
                avatar: None,
                expire_timer: Some(u32::try_from(timer).unwrap_or(0)),
                expire_timer_version: Some(u32::try_from(version).unwrap_or(1)),
                inbox_position: None,
            })
        })
        .collect();
    let Ok(net) = core.net() else { return };
    tokio::task::spawn_local(async move {
        let count = contacts.len();
        match net.send_contacts_sync(contacts).await {
            Ok(()) => info!(count, "contact sync sent to our other devices"),
            Err(e) => warn!(error = %e, "cannot send the contact sync"),
        }
    });
}

/// `request_sync {what}`: asks the primary device again (contacts, blocked, config) or reads the storage
/// service (groups; contacts also read it).
pub fn request(core: &Rc<Core>, what: &str) -> Result<()> {
    core.require_registered()?;
    match what {
        "contacts" | "blocked" | "config" => {
            if !is_secondary(core) {
                bail!("not_supported: only a linked device requests a sync");
            }
            core.db.borrow().outbox_push("sync_request", crate::ids::SELF_THREAD, &json!({"what": what}), None)?;
            set(core, what, "requested", None, None);
            core.outbox_wake.notify_one();
            if what == "contacts" {
                crate::storage::schedule(core, true);
            }
        }
        "groups" => crate::storage::schedule(core, true),
        other => bail!("unknown sync: {other}"),
    }
    Ok(())
}

/// After linking: everything the new device needs from the primary device and the storage service.
pub fn after_linking(core: &Rc<Core>) {
    for what in ["contacts", "blocked", "config"] {
        if let Err(e) = request(core, what) {
            warn!(what, error = %e, "cannot request sync");
        }
    }
}

/// On `queue_empty`: repeats what is missing (unanswered requests, failed storage reads); the primary device keeps
/// its storage service.
pub fn on_queue_empty(core: &Rc<Core>) {
    if !is_secondary(core) {
        crate::storage::on_queue_empty(core);
        return;
    }
    let now = now_ms();
    for what in ["contacts", "blocked", "config"] {
        let (state, at) = phase(core, what);
        let due = match state.as_str() {
            "done" => false,
            "requested" => now - at >= REQUEST_RETRY_MS,
            _ => true,
        };
        if due {
            info!(what, previous = %state, "requesting sync from the primary device");
            if let Err(e) = request(core, what) {
                warn!(what, error = %e, "cannot request sync");
            }
        }
    }
    let (state, at) = phase(core, "groups");
    if state != "failed" {
        crate::storage::on_queue_empty(core);
    } else if now - at >= STORAGE_RETRY_MS {
        crate::storage::schedule(core, true);
    }
}

/// The contact sync of the primary device arrived (`None`: it could not be read).
pub async fn contacts_received(core: &Rc<Core>, complete: bool, contacts: Option<Vec<Contact>>) {
    let Some(contacts) = contacts else {
        warn!(complete, "contact sync could not be read");
        set(core, "contacts", "failed", None, Some("download_failed"));
        return;
    };
    let me = core.db.borrow().self_aci().to_owned();
    let (mut with_name, mut with_number) = (0usize, 0usize);
    let mut changed = Vec::new();
    {
        let db = core.db.borrow();
        for c in &contacts {
            let aci = c.uuid.to_string();
            if aci == me {
                continue;
            }
            let number = c.phone_number.as_ref().map(|p| p.to_string()).unwrap_or_default();
            with_name += usize::from(!c.name.trim().is_empty());
            with_number += usize::from(!number.is_empty());
            if db.upsert_contact(&aci, c.name.trim(), "", &number, "").unwrap_or(false) {
                if let Ok(Some(t)) = db.refresh_contact_thread_title(&aci) {
                    changed.push(t);
                }
            }
            let thread = crate::ids::contact_thread(&aci);
            if db.thread_exists(&thread).unwrap_or(false) {
                // The primary device's view of the chat's disappearing-messages timer.
                let timer = (i64::from(c.expire_timer), i64::from(c.expire_timer_version).max(1));
                if let Ok((true, true)) = db.apply_expire_timer(&thread, timer.0, timer.1, false) {
                    if !changed.contains(&thread) {
                        changed.push(thread);
                    }
                }
            }
        }
    }
    info!(count = contacts.len(), with_name, with_number, complete, "contact sync applied");
    for t in &changed {
        core.emit_thread(t);
    }
    core.emit.emit("contacts_changed", json!({}));
    set(core, "contacts", "done", Some(contacts.len()), None);
}

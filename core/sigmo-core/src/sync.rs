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
use presage::libsignal_service::proto::ContactRecord;
use presage::libsignal_service::zkgroup::profiles::ProfileKey;
use presage::model::contacts::Contact;
use presage::store::ContentsStore;
use rusqlite::Connection;
use serde_json::{json, Value};
use tracing::{info, warn};
use uuid::Uuid;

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
                storage(core);
            }
        }
        "groups" => storage(core),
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

/// On `queue_empty`: repeats what is missing (unanswered requests, failed storage reads).
pub fn on_queue_empty(core: &Rc<Core>) {
    if !is_secondary(core) {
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
    if state == "none" || (state == "failed" && now - at >= STORAGE_RETRY_MS) {
        storage(core);
    }
}

/// Reads the storage service in the background (once at a time).
pub fn storage(core: &Rc<Core>) {
    if !is_secondary(core) || core.storage_running.replace(true) {
        return;
    }
    let core = core.clone();
    tokio::task::spawn_local(async move {
        read_storage(&core).await;
        core.storage_running.set(false);
    });
}

/// Reads the storage service: groups into the store and the timeline, contact records into the contacts.
pub(crate) async fn read_storage(core: &Rc<Core>) {
    let epoch = core.epoch.get();
    set(core, "groups", "running", None, None);
    let result = match core.net() {
        Ok(net) => net.sync_storage_service().await.map_err(|e| format!("{e:#}")),
        Err(e) => Err(e.to_string()),
    };
    if core.epoch.get() != epoch {
        return;
    }
    match result {
        Ok(s) => {
            info!(groups = s.groups, new = s.groups_new, contacts = s.contacts.len(), "storage service read");
            crate::groups::sync_all_from_store(core).await;
            apply_storage_contacts(core, &s.contacts).await;
            set(core, "groups", "done", Some(s.groups), None);
        }
        Err(e) => {
            warn!(error = %e, "cannot read the storage service");
            set(core, "groups", "failed", None, Some(&e));
        }
    }
}

/// A name of first and last name, without empty parts.
fn full_name(given: &str, family: &str) -> String {
    format!("{} {}", given.trim(), family.trim()).trim().to_owned()
}

/// Fields of a storage service contact record for the timeline: (aci, name, profile name, number, username,
/// profile key). `None` for records without ACI and contacts hidden on the primary device.
pub(crate) fn storage_contact(r: &ContactRecord) -> Option<(String, String, String, String, String, Option<[u8; 32]>)> {
    if r.hidden {
        return None;
    }
    let aci = crate::ids::aci_of(Some(&r.aci), Some(&r.aci_binary))?;
    let nickname = r.nickname.as_ref().map(|n| full_name(&n.given, &n.family)).unwrap_or_default();
    let system = full_name(&r.system_given_name, &r.system_family_name);
    let name = [nickname, system, r.system_nickname.trim().to_owned()].into_iter().find(|n| !n.is_empty()).unwrap_or_default();
    let profile_name = full_name(&r.given_name, &r.family_name);
    let key = <[u8; 32]>::try_from(r.profile_key.as_slice()).ok();
    Some((aci, name, profile_name, r.e164.clone(), r.username.clone(), key))
}

async fn store_profile_key(core: &Core, aci: &str, key: [u8; 32]) {
    let Ok(uuid) = Uuid::parse_str(aci) else { return };
    let mut store = core.store.clone();
    if let Err(e) = store.upsert_profile_key(&uuid, ProfileKey::create(key)).await {
        warn!(error = %e, "cannot store profile key");
    }
}

async fn apply_storage_contacts(core: &Rc<Core>, records: &[ContactRecord]) {
    let me = core.db.borrow().self_aci().to_owned();
    let mut fetch = Vec::new();
    let mut changed_threads = Vec::new();
    let (mut applied, mut with_name, mut with_profile_name) = (0usize, 0usize, 0usize);
    for r in records {
        let Some((aci, name, profile_name, number, username, key)) = storage_contact(r) else { continue };
        if aci == me {
            continue;
        }
        applied += 1;
        with_name += usize::from(!name.is_empty());
        with_profile_name += usize::from(!profile_name.is_empty());
        if let Some(k) = key {
            store_profile_key(core, &aci, k).await;
            fetch.push(aci.clone());
        }
        let db = core.db.borrow();
        if db.upsert_contact(&aci, &name, &profile_name, &number, &username).unwrap_or(false) {
            if let Ok(Some(t)) = db.refresh_contact_thread_title(&aci) {
                changed_threads.push(t);
            }
        }
    }
    info!(records = records.len(), applied, with_name, with_profile_name, "storage contacts applied");
    for t in &changed_threads {
        core.emit_thread(t);
    }
    core.emit.emit("contacts_changed", json!({}));
    for aci in fetch {
        crate::profile::schedule_profile_fetch(core, &aci);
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

#[cfg(test)]
mod tests {
    use super::*;
    use presage::libsignal_service::proto::contact_record::Name;

    #[test]
    fn storage_contact_fields() {
        let aci = Uuid::new_v4();
        let mut r = ContactRecord {
            aci_binary: aci.as_bytes().to_vec(),
            e164: "+4915112345678".into(),
            given_name: "Gisela".into(),
            family_name: "M".into(),
            system_given_name: "Mama".into(),
            profile_key: vec![7u8; 32],
            ..Default::default()
        };
        let (a, name, profile, number, _, key) = storage_contact(&r).unwrap();
        assert_eq!((a.as_str(), name.as_str(), profile.as_str(), number.as_str()), (aci.to_string().as_str(), "Mama", "Gisela M", "+4915112345678"));
        assert_eq!(key, Some([7u8; 32]));
        r.nickname = Some(Name { given: "Mutti".into(), family: String::new() });
        assert_eq!(storage_contact(&r).unwrap().1, "Mutti");
        r.hidden = true;
        assert!(storage_contact(&r).is_none());
        assert!(storage_contact(&ContactRecord::default()).is_none());
    }
}

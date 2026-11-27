// SPDX-License-Identifier: AGPL-3.0-or-later
//! Profile, contacts, attachments, blocking and identity verification.

use std::collections::HashSet;
use std::rc::Rc;

use anyhow::{anyhow, bail, Context, Result};
use presage::libsignal_service::profile_cipher::ProfileCipher;
use presage::libsignal_service::profile_name::ProfileName;
use presage::libsignal_service::proto::{sync_message, verified, Verified};
use presage::libsignal_service::protocol::{Aci, DeviceId, IdentityKeyStore, ProtocolAddress, ServiceId};
use presage::libsignal_service::zkgroup::profiles::ProfileKey;
use presage::libsignal_service::Profile;
use presage::store::{ContentsStore, Store};
use serde_json::{json, Value};
use tracing::{debug, info, trace, warn};
use uuid::Uuid;

use crate::core::Core;
use crate::ids;
use crate::presage_ext;
use crate::service::{self, AvatarWrite};
use crate::timeline::{now_ms, ThreadField};

/// A contact's profile is fetched again at most this often while its profile key stays the same.
pub const PROFILE_REFRESH_MS: i64 = 6 * 60 * 60 * 1000;

/// Pause between two profile fetches of the queue.
const FETCH_SPACING: std::time::Duration = std::time::Duration::from_millis(300);
/// Pause after the server limited the rate.
const FETCH_BACKOFF: std::time::Duration = std::time::Duration::from_secs(300);

fn self_aci(core: &Core) -> String {
    core.db.borrow().self_aci().to_owned()
}

fn kv(core: &Core, k: &str) -> String {
    core.db.borrow().kv_get(k).ok().flatten().unwrap_or_default()
}

fn emit_profile(core: &Core) {
    let p = core.db.borrow().query(&json!({"q": "profile"})).unwrap_or(Value::Null);
    core.emit.emit("profile_updated", json!({"profile": p}));
}

// ----------------------------------------------------------------------------------------------- profile

/// `profile_set {given_name, family_name, about, avatar}`: writes the versioned profile. Missing fields keep
/// their value; `avatar: ""` removes the picture.
pub async fn profile_set(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    // Boxed: the command futures are large and would otherwise inflate the dispatcher's future.
    Box::pin(profile_set_impl(core, cmd)).await
}

async fn profile_set_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let manager = core.manager()?;
    let field =
        |k: &str| cmd[k].as_str().map(|s| s.trim().to_owned()).unwrap_or_else(|| kv(core, &format!("profile.{k}")));
    let given = field("given_name");
    let family = field("family_name");
    let about = field("about");
    if given.is_empty() {
        bail!("given_name is empty");
    }
    let current_avatar = kv(core, "profile.avatar");
    let new_avatar = match cmd["avatar"].as_str() {
        Some(path) if !path.is_empty() => {
            let path = path.to_owned();
            Some(
                tokio::task::spawn_blocking(move || crate::media::avatar_from_file(&path))
                    .await
                    .map_err(|e| anyhow!("avatar task: {e}"))??,
            )
        }
        _ => None,
    };
    let avatar = match (cmd["avatar"].as_str(), &new_avatar) {
        (_, Some(bytes)) => AvatarWrite::New(bytes),
        (Some(""), _) => AvatarWrite::Remove,
        _ if current_avatar.is_empty() => AvatarWrite::Remove,
        _ => AvatarWrite::Keep,
    };
    let remove = matches!(avatar, AvatarWrite::Remove);
    let data = manager.registration_data();
    let name = ProfileName { given_name: given.as_str(), family_name: Some(family.as_str()).filter(|f| !f.is_empty()) };
    let push = presage_ext::identified_push_service(&manager)?;
    service::write_profile(
        &push,
        data.signal_servers,
        &mut rand::rng(),
        data.service_ids.aci(),
        data.profile_key(),
        name,
        &about,
        avatar,
    )
    .await?;

    let avatar_path = core.avatars_dir().join("self.img");
    let mut avatar_value = current_avatar;
    if let Some(bytes) = &new_avatar {
        std::fs::create_dir_all(core.avatars_dir())?;
        std::fs::write(&avatar_path, bytes)?;
        avatar_value = avatar_path.display().to_string();
    } else if remove {
        let _ = std::fs::remove_file(&avatar_path);
        avatar_value = String::new();
    }
    {
        let db = core.db.borrow();
        db.kv_set("profile.given_name", &given)?;
        db.kv_set("profile.family_name", &family)?;
        db.kv_set("profile.about", &about)?;
        db.kv_set("profile.avatar", &avatar_value)?;
        // The avatar's CDN path changed; the next own profile fetch takes it over.
        let me = db.self_aci().to_owned();
        db.kv_set(&format!("profile_fetch:{me}"), "")?;
    }
    emit_profile(core);
    let fetch_latest =
        sync_message::FetchLatest { r#type: Some(sync_message::fetch_latest::Type::LocalProfile as i32) };
    crate::send::queue_sync(core, sync_message::Content::FetchLatest(fetch_latest))?;
    let p = core.db.borrow().query(&json!({"q": "profile"}))?;
    Ok(p)
}

/// Queues a profile fetch (name, avatar) of `aci`. One worker fetches the queue in order with a pause between
/// requests, so that a large contact list or group does not run into the server's rate limit. Fetches that
/// are not due (same profile key, fetched recently) cost nothing.
pub fn schedule_profile_fetch(core: &Rc<Core>, aci: &str) {
    if Uuid::parse_str(aci).is_err() {
        return;
    }
    {
        let mut queue = core.profile_queue.borrow_mut();
        if queue.iter().any(|a| a == aci) {
            return;
        }
        queue.push_back(aci.to_owned());
    }
    if core.profile_worker.replace(true) {
        return;
    }
    let core = core.clone();
    let epoch = core.epoch.get();
    tokio::task::spawn_local(async move {
        let (mut fetched, mut failed) = (0usize, 0usize);
        loop {
            let next = core.profile_queue.borrow_mut().pop_front();
            let Some(aci) = next else { break };
            if core.epoch.get() != epoch {
                break;
            }
            match fetch_profile(&core, &aci, epoch).await {
                Ok(false) => continue,
                Ok(true) => fetched += 1,
                Err(e) if e.to_string().ends_with("rate_limited") => {
                    warn!(%aci, "profile fetches rate limited, pausing");
                    core.profile_queue.borrow_mut().push_front(aci);
                    tokio::time::sleep(FETCH_BACKOFF).await;
                }
                Err(e) => {
                    failed += 1;
                    debug!(%aci, error = %e, "profile fetch failed");
                }
            }
            tokio::time::sleep(FETCH_SPACING).await;
        }
        core.profile_worker.set(false);
        if fetched + failed > 0 {
            info!(fetched, failed, "profile fetches done");
        }
    });
}

/// Fetches a profile now, regardless of the refresh interval (for example on the sync message
/// `FetchLatest(LocalProfile)` with our own ACI, after a profile change on another device).
pub fn refetch_profile(core: &Rc<Core>, aci: &str) {
    let _ = core.db.borrow().kv_set(&format!("profile_fetch:{aci}"), "");
    schedule_profile_fetch(core, aci);
}

/// Value of the `profile_fetch:<aci>` marker: time of the last fetch and the profile key version it used.
fn fetch_marker(now: i64, version: &str) -> String {
    format!("{now}:{version}")
}

/// Whether a profile has to be fetched, given the stored marker.
fn fetch_due(marker: &str, version: &str, now: i64) -> bool {
    let Some((ts, v)) = marker.split_once(':') else { return true };
    v != version || ts.parse::<i64>().map_or(true, |ts| now - ts >= PROFILE_REFRESH_MS)
}

/// Fetches a profile when due. True when the server was asked.
async fn fetch_profile(core: &Rc<Core>, aci: &str, epoch: u64) -> Result<bool> {
    let uuid = Uuid::parse_str(aci)?;
    let manager = core.manager()?;
    let is_self = aci == self_aci(core);
    let key = if is_self {
        manager.registration_data().profile_key()
    } else {
        match core.store.profile_key(&ServiceId::Aci(uuid.into())).await? {
            Some(key) => key,
            None => {
                trace!(%aci, "no profile key, profile not fetched");
                return Ok(false);
            }
        }
    };
    let version = service::profile_key_version(&key, Aci::from(uuid));
    let marker_key = format!("profile_fetch:{aci}");
    let now = now_ms();
    if !fetch_due(&kv(core, &marker_key), &version, now) {
        return Ok(false);
    }
    let push = presage_ext::identified_push_service(&manager)?;
    let profile = match service::fetch_profile(&push, Aci::from(uuid), key).await {
        Ok(p) => p,
        Err(e) if e.to_string() == service::NOT_FOUND => {
            core.db.borrow().kv_set(&marker_key, &fetch_marker(now, &version))?;
            return Ok(true);
        }
        Err(e) => return Err(e),
    };
    if core.epoch.get() != epoch {
        return Ok(true);
    }
    core.db.borrow().kv_set(&marker_key, &fetch_marker(now, &version))?;
    let avatar = update_profile_avatar(core, aci, is_self, &profile, key).await;
    if core.epoch.get() == epoch {
        apply_profile(core, aci, is_self, &profile, avatar);
    }
    Ok(true)
}

/// Downloads the profile avatar when its CDN path changed. Returns the local path ("" = none), or None when
/// unchanged or failed.
async fn update_profile_avatar(
    core: &Core,
    aci: &str,
    is_self: bool,
    profile: &Profile,
    key: ProfileKey,
) -> Option<String> {
    let known_key = format!("profile_avatar:{aci}");
    let cdn_path = profile.avatar.clone().unwrap_or_default();
    if kv(core, &known_key) == cdn_path {
        return None;
    }
    let file = core.avatars_dir().join(if is_self { "self.img".to_owned() } else { format!("c_{aci}.img") });
    let local = if cdn_path.is_empty() {
        let _ = std::fs::remove_file(&file);
        String::new()
    } else {
        let servers = core.manager().ok()?.registration_data().signal_servers;
        let encrypted = match service::cdn0_get(servers, &cdn_path).await {
            Ok(b) => b,
            Err(e) => {
                debug!(error = %e, "profile avatar download failed");
                return None;
            }
        };
        let plain = ProfileCipher::new(key).decrypt_avatar(&encrypted).ok()?;
        std::fs::create_dir_all(core.avatars_dir()).ok()?;
        std::fs::write(&file, plain).ok()?;
        file.display().to_string()
    };
    let _ = core.db.borrow().kv_set(&known_key, &cdn_path);
    Some(local)
}

fn apply_profile(core: &Core, aci: &str, is_self: bool, profile: &Profile, avatar: Option<String>) {
    let name = profile.name.as_ref();
    if is_self {
        let stored = (|| -> Result<()> {
            let db = core.db.borrow();
            db.kv_set("profile.given_name", name.map(|n| n.given_name.as_str()).unwrap_or_default())?;
            db.kv_set("profile.family_name", name.and_then(|n| n.family_name.as_deref()).unwrap_or_default())?;
            db.kv_set("profile.about", profile.about.as_deref().unwrap_or_default())?;
            if let Some(a) = &avatar {
                db.kv_set("profile.avatar", a)?;
            }
            Ok(())
        })();
        if let Err(e) = stored {
            warn!(error = %e, "cannot store the own profile");
        }
        emit_profile(core);
        return;
    }
    let (changed, thread) = {
        let db = core.db.borrow();
        let display = name.map(|n| n.to_string()).unwrap_or_default();
        let mut changed = db.upsert_contact(aci, "", display.trim(), "", "").unwrap_or_else(|e| {
            warn!(error = %e, "cannot store a profile");
            false
        });
        if let Some(a) = &avatar {
            changed |= db.set_contact_avatar(aci, a).is_ok();
        }
        (changed, db.refresh_contact_thread_title(aci).ok().flatten())
    };
    if let Some(t) = thread {
        core.emit_thread(&t);
    }
    if changed {
        core.emit.emit("contacts_changed", json!({}));
    }
}

// ---------------------------------------------------------------------------------------------- contacts

/// Normalizes a phone number to E.164 ("+..."); accepts spaces, dashes, brackets and a "00" prefix.
pub fn normalize_phone(s: &str) -> Option<String> {
    let digits: String = s.chars().filter(|c| !matches!(c, ' ' | '-' | '(' | ')' | '/' | '.')).collect();
    let rest = digits.strip_prefix('+').or_else(|| digits.strip_prefix("00"))?;
    (rest.len() >= 6 && rest.len() <= 15 && rest.bytes().all(|b| b.is_ascii_digit()) && !rest.starts_with('0'))
        .then(|| format!("+{rest}"))
}

/// `contact_lookup {phone | username}` -> `{aci, name}` or error `not_found`.
pub async fn contact_lookup(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    // Boxed: the command futures are large and would otherwise inflate the dispatcher's future.
    Box::pin(contact_lookup_impl(core, cmd)).await
}

async fn contact_lookup_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let mut manager = core.manager()?;
    let phone = cmd["phone"].as_str().filter(|s| !s.trim().is_empty());
    let username = cmd["username"].as_str().map(|s| s.trim().trim_start_matches('@')).filter(|s| !s.is_empty());
    let aci: Uuid = if let Some(phone) = phone {
        let number = normalize_phone(phone).ok_or_else(|| anyhow!("invalid_phone"))?;
        let found = manager
            .discover_contacts_by_phone_number([number.as_str()])
            .await
            .map_err(|e| anyhow!("contact discovery: {e}"))?;
        let aci = found
            .into_iter()
            .find_map(|(_, sid)| match sid {
                Some(ServiceId::Aci(a)) => Some(Uuid::from(a)),
                _ => None,
            })
            .ok_or_else(|| anyhow!(service::NOT_FOUND))?;
        core.db.borrow().upsert_contact(&aci.to_string(), "", "", &number, "")?;
        core.emit.emit("contacts_changed", json!({}));
        aci
    } else if let Some(username) = username {
        let aci = manager
            .lookup_username(username)
            .await
            .map_err(|e| anyhow!("username lookup: {e}"))?
            .ok_or_else(|| anyhow!(service::NOT_FOUND))?;
        let aci = Uuid::from(aci);
        core.db.borrow().upsert_contact(&aci.to_string(), "", "", "", username)?;
        core.emit.emit("contacts_changed", json!({}));
        aci
    } else {
        bail!("phone or username required");
    };
    let aci = aci.to_string();
    schedule_profile_fetch(core, &aci);
    let name = core.db.borrow().display_name(&aci)?;
    Ok(json!({"aci": aci, "name": name}))
}

// ---------------------------------------------------------------------------------------------- blocking

/// The sync message carrying the whole block list (contacts as (ACI, number), groups as thread ids).
fn blocked_message(contacts: &[(String, String)], groups: &[String]) -> sync_message::Blocked {
    sync_message::Blocked {
        numbers: contacts.iter().map(|(_, n)| n.clone()).filter(|n| !n.is_empty()).collect(),
        acis: contacts.iter().map(|(a, _)| a.clone()).collect(),
        group_ids: groups.iter().filter_map(|g| hex::decode(g.strip_prefix("g:")?).ok()).collect(),
        acis_binary: contacts
            .iter()
            .filter_map(|(a, _)| Uuid::parse_str(a).ok())
            .map(|u| u.as_bytes().to_vec())
            .collect(),
    }
}

/// `block {aci | group, blocked}`: local block list, synced to our other devices through the outbox. The
/// storage service record is not written (libsignal-service has no storage service writes).
pub async fn block(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    // Boxed: the command futures are large and would otherwise inflate the dispatcher's future.
    Box::pin(block_impl(core, cmd)).await
}

async fn block_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let blocked = cmd["blocked"].as_bool().unwrap_or(true);
    let thread = if let Some(group) = cmd["group"].as_str().filter(|s| !s.is_empty()) {
        if !matches!(ids::parse_thread(group), Ok(ids::ThreadRef::Group(_))) {
            bail!("invalid group: {group}");
        }
        let db = core.db.borrow();
        if !db.thread_exists(group)? {
            bail!("unknown group: {group}");
        }
        db.set_thread_field(group, ThreadField::Blocked, i64::from(blocked).into())?;
        Some(group.to_owned())
    } else {
        let aci = ids::parse_aci(cmd["aci"].as_str().unwrap_or_default())?.to_string();
        let db = core.db.borrow();
        db.set_contact_blocked(&aci, blocked)?;
        db.refresh_contact_thread_title(&aci)?
    };
    if let Some(t) = &thread {
        core.emit_thread(t);
    }
    core.emit.emit("contacts_changed", json!({}));
    let (contacts, groups) = core.db.borrow().blocked_lists()?;
    let queued = core.manager.borrow().is_some();
    if queued {
        crate::send::queue_sync(core, sync_message::Content::Blocked(blocked_message(&contacts, &groups)))?;
    }
    Ok(json!({"blocked": blocked, "synced": queued}))
}

/// Blocked list synced from the primary device: replaces the local block list.
pub fn apply_blocked_sync(core: &Rc<Core>, blocked: &sync_message::Blocked) {
    let mut acis: HashSet<String> =
        blocked.acis.iter().filter_map(|a| Uuid::parse_str(a).ok()).map(|u| u.to_string()).collect();
    acis.extend(blocked.acis_binary.iter().filter_map(|b| Uuid::from_slice(b).ok()).map(|u| u.to_string()));
    let groups: HashSet<String> = blocked.group_ids.iter().map(|g| format!("g:{}", hex::encode(g))).collect();
    let mut changed = Vec::new();
    {
        let db = core.db.borrow();
        for n in &blocked.numbers {
            if let Ok(Some(a)) = db.contact_by_number(n) {
                acis.insert(a);
            }
        }
        let (current, current_groups) = match db.blocked_lists() {
            Ok(it) => it,
            Err(e) => {
                warn!(error = %e, "cannot read block list");
                return;
            }
        };
        let current: HashSet<String> = current.into_iter().map(|(a, _)| a).collect();
        let current_groups: HashSet<String> = current_groups.into_iter().collect();
        for a in acis.symmetric_difference(&current) {
            if let Err(e) = db.set_contact_blocked(a, acis.contains(a)) {
                warn!(error = %e, "cannot store block state");
            }
            if let Ok(Some(t)) = db.refresh_contact_thread_title(a) {
                changed.push(t);
            }
        }
        for g in groups.symmetric_difference(&current_groups) {
            if db.thread_exists(g).unwrap_or(false) {
                if let Err(e) = db.set_thread_field(g, ThreadField::Blocked, i64::from(groups.contains(g)).into()) {
                    warn!(error = %e, "cannot store block state");
                }
                changed.push(g.clone());
            }
        }
    }
    for t in changed {
        core.emit_thread(&t);
    }
    core.emit.emit("contacts_changed", json!({}));
}

// ---------------------------------------------------------------------------------------------- identity

fn protocol_address(aci: &str) -> Result<ProtocolAddress> {
    Ok(ProtocolAddress::new(aci.to_owned(), DeviceId::try_from(1u32).map_err(|e| anyhow!("{e}"))?))
}

async fn store_identity(core: &Core, aci: &str) -> Result<Option<Vec<u8>>> {
    let key = core
        .store
        .aci_protocol_store()
        .get_identity(&protocol_address(aci)?)
        .await
        .map_err(|e| anyhow!("identity store: {e}"))?;
    Ok(key.map(|k| k.serialize().to_vec()))
}

/// A changed identity key of `aci`: event `identity_changed {aci}` and a system entry in the chat.
fn identity_changed(core: &Core, aci: &str) {
    info!(%aci, "identity key changed");
    core.emit.emit("identity_changed", json!({"aci": aci}));
    let thread = ids::contact_thread(aci);
    if core.db.borrow().thread_exists(&thread).unwrap_or(false) {
        crate::receive::system_entry(core, &thread, aci, false, now_ms(), 0, "identity_changed");
    }
}

/// Copies identity keys of known contacts from the presage protocol store into `contacts.identity_key`
/// (Timeline::set_identity) and reports changed keys. Called on `queue_empty`.
pub async fn refresh_identities(core: &Rc<Core>) {
    let acis = match core.db.borrow().known_acis() {
        Ok(a) => a.into_iter().filter(|a| Uuid::parse_str(a).is_ok()).collect::<Vec<_>>(),
        Err(e) => {
            warn!(error = %e, "cannot list contacts");
            return;
        }
    };
    for aci in acis {
        let key = match store_identity(core, &aci).await {
            Ok(Some(k)) => k,
            Ok(None) => continue,
            Err(e) => {
                debug!(error = %e, "identity lookup failed");
                continue;
            }
        };
        if core.db.borrow().set_identity(&aci, &key).unwrap_or(false) {
            identity_changed(core, &aci);
        }
    }
}

/// `verify_identity {aci, verified}`: marks the current safety number as verified (or not) and syncs the
/// state to our other devices. Answers like the `identity` query.
pub async fn verify_identity(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    // Boxed: the command futures are large and would otherwise inflate the dispatcher's future.
    Box::pin(verify_identity_impl(core, cmd)).await
}

async fn verify_identity_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let aci = ids::parse_aci(cmd["aci"].as_str().unwrap_or_default())?.to_string();
    let verified = cmd["verified"].as_bool().unwrap_or(true);
    let key = store_identity(core, &aci).await?.ok_or_else(|| anyhow!("no_identity"))?;
    let changed = {
        let db = core.db.borrow();
        let changed = db.set_identity(&aci, &key)?;
        db.set_verified(&aci, verified)?;
        changed
    };
    if changed {
        identity_changed(core, &aci);
    }
    let state = if verified { verified::State::Verified } else { verified::State::Default };
    let uuid = Uuid::parse_str(&aci)?;
    crate::send::queue_sync(
        core,
        sync_message::Content::Verified(Verified {
            destination_aci: Some(aci.clone()),
            destination_aci_binary: Some(uuid.as_bytes().to_vec()),
            identity_key: Some(key),
            state: Some(state as i32),
            null_message: None,
        }),
    )?;
    let identity = core.db.borrow().query(&json!({"q": "identity", "aci": aci})).context("identity")?;
    if let Some(t) = core.db.borrow().refresh_contact_thread_title(&aci).ok().flatten() {
        core.emit_thread(&t);
    }
    Ok(identity)
}

/// Verification state synced from another device (`SyncMessage.verified`).
pub fn apply_verified_sync(core: &Rc<Core>, v: &Verified) {
    let Some(aci) = ids::aci_of(v.destination_aci.as_deref(), v.destination_aci_binary.as_deref()) else { return };
    let verified = v.state == Some(verified::State::Verified as i32);
    let changed = {
        let db = core.db.borrow();
        let changed = match v.identity_key.as_deref().filter(|k| !k.is_empty()) {
            Some(key) => db.set_identity(&aci, key).unwrap_or(false),
            None => false,
        };
        if let Err(e) = db.set_verified(&aci, verified) {
            warn!(error = %e, "cannot store verification state");
        }
        changed
    };
    if changed {
        identity_changed(core, &aci);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Collects events of a core started on a temporary, unregistered account.
    struct Sink(std::sync::Mutex<Vec<Value>>);

    impl crate::EventSink for std::sync::Arc<Sink> {
        fn deliver(&self, json: &str) {
            self.0.lock().unwrap().push(serde_json::from_str(json).unwrap());
        }
    }

    fn run(core: &crate::CoreHandle, sink: &Sink, cmd: Value) -> Value {
        let id = core.command(&cmd.to_string());
        for _ in 0..500 {
            if let Some(r) = sink.0.lock().unwrap().iter().find(|e| e["ev"] == "result" && e["id"] == id) {
                return r.clone();
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no result for {cmd}");
    }

    #[test]
    fn commands_without_account() {
        let dir = tempfile::tempdir().unwrap();
        let sink = std::sync::Arc::new(Sink(Default::default()));
        let core = crate::start(crate::Config::new(dir.path(), ""), Box::new(sink.clone())).unwrap();
        let aci = Uuid::new_v4().to_string();
        // Blocking works locally; the sync to other devices needs an account.
        let r = run(&core, &sink, json!({"cmd": "block", "aci": aci, "blocked": true}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["data"]["synced"], false);
        let r = run(&core, &sink, json!({"cmd": "block", "group": "g:00", "blocked": true}));
        assert_eq!(r["ok"], false);
        let r = run(&core, &sink, json!({"cmd": "attachment_download", "message_id": 1, "index": 0}));
        assert_eq!(r["error"], "not_found");
        let r = run(&core, &sink, json!({"cmd": "group_leave", "group": format!("g:{}", "ab".repeat(32))}));
        assert!(r["error"].as_str().unwrap().starts_with("unknown group"), "{r}");
        let r = run(&core, &sink, json!({"cmd": "contact_lookup", "phone": "+4915112345678"}));
        assert_eq!(r["error"], "not_registered");
        let r = run(&core, &sink, json!({"cmd": "profile_set", "given_name": "A"}));
        assert_eq!(r["error"], "not_registered");
        core.shutdown();
    }

    #[test]
    fn phone_numbers() {
        assert_eq!(normalize_phone("+49 151 1234-5678").as_deref(), Some("+4915112345678"));
        assert_eq!(normalize_phone("0049 (151) 12345678").as_deref(), Some("+4915112345678"));
        assert_eq!(normalize_phone("0151 12345678"), None);
        assert_eq!(normalize_phone("+49abc"), None);
        assert_eq!(normalize_phone("+1"), None);
    }

    #[test]
    fn profile_fetch_interval() {
        let now = 10 * PROFILE_REFRESH_MS;
        assert!(fetch_due("", "v1", now));
        assert!(!fetch_due(&fetch_marker(now - 1000, "v1"), "v1", now));
        assert!(fetch_due(&fetch_marker(now - 1000, "v0"), "v1", now));
        assert!(fetch_due(&fetch_marker(now - PROFILE_REFRESH_MS, "v1"), "v1", now));
    }

    #[test]
    fn safety_number_format() {
        use presage::libsignal_service::protocol::IdentityKeyPair;
        let mut rng = rand::rng();
        let (a, b) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
        let ka = IdentityKeyPair::generate(&mut rng).identity_key().serialize().to_vec();
        let kb = IdentityKeyPair::generate(&mut rng).identity_key().serialize().to_vec();
        let mine = crate::identity::safety_number(&a, &ka, &b, &kb).unwrap();
        let theirs = crate::identity::safety_number(&b, &kb, &a, &ka).unwrap();
        // Both sides see the same 60 digits in 12 blocks of five.
        assert_eq!(mine, theirs);
        let blocks: Vec<&str> = mine.split(' ').collect();
        assert_eq!(blocks.len(), 12);
        assert!(blocks.iter().all(|b| b.len() == 5 && b.bytes().all(|c| c.is_ascii_digit())));
        let other = IdentityKeyPair::generate(&mut rng).identity_key().serialize().to_vec();
        assert_ne!(crate::identity::safety_number(&a, &ka, &b, &other).unwrap(), mine);
    }

    #[test]
    fn block_list_message() {
        let a = Uuid::new_v4().to_string();
        let b = Uuid::new_v4().to_string();
        let m = blocked_message(&[(a.clone(), "+4915112345678".into()), (b.clone(), String::new())], &[format!("g:{}", "07".repeat(32))]);
        assert_eq!(m.acis, vec![a.clone(), b]);
        assert_eq!(m.numbers, vec!["+4915112345678".to_owned()]);
        assert_eq!(m.acis_binary[0], Uuid::parse_str(&a).unwrap().as_bytes().to_vec());
        assert_eq!(m.group_ids, vec![vec![7u8; 32]]);
    }
}

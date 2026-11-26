// SPDX-License-Identifier: AGPL-3.0-or-later
//! Profile, contacts, attachments, blocking and identity verification.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use anyhow::{anyhow, bail, Context, Result};
use presage::libsignal_service::content::ContentBody;
use presage::libsignal_service::profile_cipher::ProfileCipher;
use presage::libsignal_service::profile_name::ProfileName;
use presage::libsignal_service::proto::{sync_message, verified, SyncMessage, Verified};
use presage::libsignal_service::protocol::{Aci, DeviceId, IdentityKeyStore, ProtocolAddress, ServiceId};
use presage::libsignal_service::zkgroup::profiles::ProfileKey;
use presage::libsignal_service::Profile;
use presage::store::{ContentsStore, Store};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use tracing::{debug, warn};
use uuid::Uuid;

use crate::core::Core;
use crate::ids;
use crate::presage_ext;
use crate::service::{self, AvatarWrite};
use crate::timeline::{now_ms, ThreadField};

/// A contact's profile is fetched again at most this often while its profile key stays the same.
pub const PROFILE_REFRESH_MS: i64 = 6 * 60 * 60 * 1000;

thread_local! {
    /// Profile fetches in flight (ACIs); everything runs on the core thread.
    static FETCHING: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

fn self_aci(core: &Core) -> String {
    core.db.borrow().self_aci().to_owned()
}

fn kv(core: &Core, k: &str) -> String {
    core.db.borrow().kv_get(k).ok().flatten().unwrap_or_default()
}

fn parse_aci(s: &str) -> Result<Uuid> {
    Uuid::parse_str(s.strip_prefix("c:").unwrap_or(s)).map_err(|_| anyhow!("invalid aci: {s}"))
}

fn emit_profile(core: &Core) {
    let p = core.db.borrow().query(&json!({"q": "profile"})).unwrap_or(Value::Null);
    core.emit.emit("profile_updated", json!({"profile": p}));
}

/// Sends a sync message to our other devices.
async fn send_sync(core: &Core, message: SyncMessage) -> Result<()> {
    let mut manager = core.manager()?;
    let own = manager.registration_data().service_ids.aci();
    manager
        .send_message(own, ContentBody::SynchronizeMessage(message), now_ms() as u64)
        .await
        .map_err(|e| anyhow!("sync message: {e}"))?;
    Ok(())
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
    let sync = SyncMessage { content: Some(sync_message::Content::FetchLatest(fetch_latest)), ..Default::default() };
    if let Err(e) = send_sync(core, sync).await {
        debug!(error = %e, "cannot ask other devices to refresh the profile");
    }
    let p = core.db.borrow().query(&json!({"q": "profile"}))?;
    Ok(p)
}

/// A data message carried a profile key: fetch name/avatar of `aci` in the background (spawn_local, deduplicated),
/// store them (Timeline::upsert_contact profile_name, set_contact_avatar), refresh the thread title, emit events.
pub fn schedule_profile_fetch(core: &Rc<Core>, aci: &str) {
    if Uuid::parse_str(aci).is_err() || !FETCHING.with(|f| f.borrow_mut().insert(aci.to_owned())) {
        return;
    }
    let core = core.clone();
    let aci = aci.to_owned();
    tokio::task::spawn_local(async move {
        if let Err(e) = fetch_profile(&core, &aci).await {
            debug!(%aci, error = %e, "profile fetch failed");
        }
        FETCHING.with(|f| f.borrow_mut().remove(&aci));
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

async fn fetch_profile(core: &Rc<Core>, aci: &str) -> Result<()> {
    let uuid = Uuid::parse_str(aci)?;
    let manager = core.manager()?;
    let is_self = aci == self_aci(core);
    let key = if is_self {
        manager.registration_data().profile_key()
    } else {
        let Some(key) = core.store.profile_key(&ServiceId::Aci(uuid.into())).await? else { return Ok(()) };
        key
    };
    let version = service::profile_key_version(&key, Aci::from(uuid));
    let marker_key = format!("profile_fetch:{aci}");
    let now = now_ms();
    if !fetch_due(&kv(core, &marker_key), &version, now) {
        return Ok(());
    }
    let push = presage_ext::identified_push_service(&manager)?;
    let profile = match service::fetch_profile(&push, Aci::from(uuid), key).await {
        Ok(p) => p,
        Err(e) if e.to_string() == service::NOT_FOUND => {
            core.db.borrow().kv_set(&marker_key, &fetch_marker(now, &version))?;
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    core.db.borrow().kv_set(&marker_key, &fetch_marker(now, &version))?;
    let avatar = update_profile_avatar(core, aci, is_self, &profile, key).await;
    apply_profile(core, aci, is_self, &profile, avatar);
    Ok(())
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
        {
            let db = core.db.borrow();
            let _ = db.kv_set("profile.given_name", name.map(|n| n.given_name.as_str()).unwrap_or_default());
            let _ = db.kv_set("profile.family_name", name.and_then(|n| n.family_name.as_deref()).unwrap_or_default());
            let _ = db.kv_set("profile.about", profile.about.as_deref().unwrap_or_default());
            if let Some(a) = &avatar {
                let _ = db.kv_set("profile.avatar", a);
            }
        }
        emit_profile(core);
        return;
    }
    let thread = {
        let db = core.db.borrow();
        let display = name.map(|n| n.to_string()).unwrap_or_default();
        let _ = db.upsert_contact(aci, "", display.trim(), "", "");
        if let Some(a) = &avatar {
            let _ = db.set_contact_avatar(aci, a);
        }
        db.refresh_contact_thread_title(aci).ok().flatten()
    };
    if let Some(t) = thread {
        core.emit_thread(&t);
    }
}

// ---------------------------------------------------------------------------------------------- contacts

/// Mirrors presage's contact list (contact sync from the primary) into the timeline `contacts` table
/// (name, number) and refreshes contact thread titles. Called after start/linking and on `Received::Contacts`.
pub async fn sync_contacts_from_store(core: &Rc<Core>) {
    let contacts = match core.store.contacts().await {
        Ok(it) => it.filter_map(|c| c.ok()).collect::<Vec<_>>(),
        Err(e) => {
            warn!(error = %e, "cannot list contacts");
            return;
        }
    };
    let me = self_aci(core);
    let mut changed = Vec::new();
    let mut with_thread = Vec::new();
    {
        let db = core.db.borrow();
        for c in &contacts {
            let aci = c.uuid.to_string();
            if aci == me {
                continue;
            }
            let number = c.phone_number.as_ref().map(|p| p.to_string()).unwrap_or_default();
            if db.upsert_contact(&aci, c.name.trim(), "", &number, "").unwrap_or(false) {
                if let Ok(Some(t)) = db.refresh_contact_thread_title(&aci) {
                    changed.push(t);
                }
            }
            let thread = ids::contact_thread(&aci);
            if db.thread_exists(&thread).unwrap_or(false) {
                // The primary device's view of the chat's disappearing-messages timer.
                let timer = (i64::from(c.expire_timer), i64::from(c.expire_timer_version));
                if let Ok((true, true)) = db.apply_expire_timer(&thread, timer.0, timer.1.max(1), false) {
                    if !changed.contains(&thread) {
                        changed.push(thread);
                    }
                }
                with_thread.push(aci);
            }
        }
    }
    for t in changed {
        core.emit_thread(&t);
    }
    // Profiles of people we chat with, and our own (name and avatar set on another device).
    for aci in with_thread {
        schedule_profile_fetch(core, &aci);
    }
    if !me.is_empty() {
        schedule_profile_fetch(core, &me);
    }
}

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
        aci
    } else if let Some(username) = username {
        let aci = manager
            .lookup_username(username)
            .await
            .map_err(|e| anyhow!("username lookup: {e}"))?
            .ok_or_else(|| anyhow!(service::NOT_FOUND))?;
        let aci = Uuid::from(aci);
        core.db.borrow().upsert_contact(&aci.to_string(), "", "", "", username)?;
        aci
    } else {
        bail!("phone or username required");
    };
    let aci = aci.to_string();
    schedule_profile_fetch(core, &aci);
    let name = core.db.borrow().display_name(&aci)?;
    Ok(json!({"aci": aci, "name": name}))
}

// ------------------------------------------------------------------------------------------- attachments

pub async fn attachment_download(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    crate::attachments::attachment_download(core, cmd).await
}

/// Starts the download of small attachments (images, voice notes) of a new message in the background.
pub fn auto_download(core: &Rc<Core>, message_id: i64) {
    crate::attachments::auto_download(core, message_id)
}

// ---------------------------------------------------------------------------------------------- blocking

/// Blocked contacts (ACI, number) and groups (32 byte id) of the timeline.
fn blocked_lists(core: &Core) -> Result<(Vec<(String, String)>, Vec<Vec<u8>>)> {
    let db = core.db.borrow();
    let conn = db.conn();
    let contacts = conn
        .prepare("SELECT aci, number FROM contacts WHERE blocked = 1")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let groups = conn
        .prepare("SELECT id FROM threads WHERE kind = 'group' AND blocked = 1")?
        .query_map([], |r| r.get::<_, String>(0))?
        .filter_map(|r| r.ok())
        .filter_map(|id| hex::decode(id.strip_prefix("g:")?).ok())
        .collect();
    Ok((contacts, groups))
}

/// The sync message carrying the whole block list.
fn blocked_message(contacts: &[(String, String)], groups: &[Vec<u8>]) -> sync_message::Blocked {
    sync_message::Blocked {
        numbers: contacts.iter().map(|(_, n)| n.clone()).filter(|n| !n.is_empty()).collect(),
        acis: contacts.iter().map(|(a, _)| a.clone()).collect(),
        group_ids: groups.to_vec(),
        acis_binary: contacts
            .iter()
            .filter_map(|(a, _)| Uuid::parse_str(a).ok())
            .map(|u| u.as_bytes().to_vec())
            .collect(),
    }
}

/// `block {aci | group, blocked}`: local block list, synced to our other devices. The storage service
/// record is not written (libsignal-service has no storage service writes).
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
        let aci = parse_aci(cmd["aci"].as_str().unwrap_or_default())?.to_string();
        let db = core.db.borrow();
        db.set_contact_blocked(&aci, blocked)?;
        db.refresh_contact_thread_title(&aci)?
    };
    if let Some(t) = &thread {
        core.emit_thread(t);
    }
    let (contacts, groups) = blocked_lists(core)?;
    let sync = SyncMessage {
        content: Some(sync_message::Content::Blocked(blocked_message(&contacts, &groups))),
        ..Default::default()
    };
    let synced = match send_sync(core, sync).await {
        Ok(()) => true,
        Err(e) => {
            warn!(error = %e, "cannot sync the block list");
            false
        }
    };
    Ok(json!({"blocked": blocked, "synced": synced}))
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
            let found: Option<String> = db
                .conn()
                .query_row("SELECT aci FROM contacts WHERE number = ?1", [n], |r| r.get(0))
                .optional()
                .ok()
                .flatten();
            if let Some(a) = found {
                acis.insert(a);
            }
        }
        let (current, current_groups) = match blocked_lists(core) {
            Ok(it) => it,
            Err(e) => {
                warn!(error = %e, "cannot read block list");
                return;
            }
        };
        let current: HashSet<String> = current.into_iter().map(|(a, _)| a).collect();
        let current_groups: HashSet<String> = current_groups.iter().map(|g| format!("g:{}", hex::encode(g))).collect();
        for a in acis.symmetric_difference(&current) {
            let block = acis.contains(a);
            let _ = db.set_contact_blocked(a, block);
            if let Ok(Some(t)) = db.refresh_contact_thread_title(a) {
                changed.push(t);
            }
        }
        for g in groups.symmetric_difference(&current_groups) {
            if db.thread_exists(g).unwrap_or(false) {
                let _ = db.set_thread_field(g, ThreadField::Blocked, i64::from(groups.contains(g)).into());
                changed.push(g.clone());
            }
        }
    }
    for t in changed {
        core.emit_thread(&t);
    }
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

/// Copies identity keys of known contacts from the presage protocol store into `contacts.identity_key`
/// (Timeline::set_identity) and emits `identity_changed {aci}` when a key changed. Called on `queue_empty`.
pub async fn refresh_identities(core: &Rc<Core>) {
    let acis: Vec<String> = {
        let db = core.db.borrow();
        let me = db.self_aci().to_owned();
        let rows = db
            .conn()
            .prepare("SELECT aci FROM contacts UNION SELECT substr(id, 3) FROM threads WHERE kind = 'contact'")
            .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>());
        match rows {
            Ok(r) => r.into_iter().filter(|a| *a != me && Uuid::parse_str(a).is_ok()).collect(),
            Err(e) => {
                warn!(error = %e, "cannot list contacts");
                return;
            }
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
        let changed = core.db.borrow().set_identity(&aci, &key).unwrap_or(false);
        if changed {
            core.emit.emit("identity_changed", json!({"aci": aci}));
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
    let aci = parse_aci(cmd["aci"].as_str().unwrap_or_default())?.to_string();
    let verified = cmd["verified"].as_bool().unwrap_or(true);
    let key = store_identity(core, &aci).await?.ok_or_else(|| anyhow!("no_identity"))?;
    {
        let db = core.db.borrow();
        if db.set_identity(&aci, &key)? {
            core.emit.emit("identity_changed", json!({"aci": aci}));
        }
        db.set_verified(&aci, verified)?;
    }
    let state = if verified { verified::State::Verified } else { verified::State::Default };
    let uuid = Uuid::parse_str(&aci)?;
    let sync = SyncMessage {
        content: Some(sync_message::Content::Verified(Verified {
            destination_aci: Some(aci.clone()),
            destination_aci_binary: Some(uuid.as_bytes().to_vec()),
            identity_key: Some(key),
            state: Some(state as i32),
            null_message: None,
        })),
        ..Default::default()
    };
    if let Err(e) = send_sync(core, sync).await {
        debug!(error = %e, "cannot sync verification state");
    }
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
    let db = core.db.borrow();
    if let Some(key) = v.identity_key.as_deref().filter(|k| !k.is_empty()) {
        if db.set_identity(&aci, key).unwrap_or(false) {
            core.emit.emit("identity_changed", json!({"aci": aci}));
        }
    }
    if let Err(e) = db.set_verified(&aci, verified) {
        warn!(error = %e, "cannot store verification state");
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
        let m = blocked_message(&[(a.clone(), "+4915112345678".into()), (b.clone(), String::new())], &[vec![7u8; 32]]);
        assert_eq!(m.acis, vec![a.clone(), b]);
        assert_eq!(m.numbers, vec!["+4915112345678".to_owned()]);
        assert_eq!(m.acis_binary[0], Uuid::parse_str(&a).unwrap().as_bytes().to_vec());
        assert_eq!(m.group_ids, vec![vec![7u8; 32]]);
    }
}

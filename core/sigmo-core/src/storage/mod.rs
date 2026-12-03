// SPDX-License-Identifier: AGPL-3.0-or-later
//! The storage service: the account's state shared by all its devices (contacts, groups, the account record),
//! encrypted on the server under a versioned manifest. Sigmo keeps a mirror of the records it reads (contacts,
//! groups v2, account) in `sigmo.db`, byte for byte as read, and from them takes names, profile keys, the
//! groups and the chat state (muted, archived, blocked; see `crate::chat_state`).
//!
//! A sync reads what changed since the mirrored manifest version (new record ids; a changed record always gets a
//! new id) and applies it, then writes the chat state changed here (`storage_pending`) into the records of those
//! chats. Records are patched on the wire, so fields Sigmo does not know stay as they are, and the new manifest
//! keeps every identifier Sigmo did not touch. A write against an outdated version is refused by the server
//! (409); the sync then reads the other device's changes first and writes again. Afterwards the other devices
//! are told to fetch the manifest (`FetchLatest`), as they tell us.
//!
//! Remote changes never overwrite a local change that is not written yet (per chat and field); on a linked device
//! a chat without a record keeps its change pending until the primary device creates one (a linked Sigmo does not
//! create records, which could duplicate those of the primary device).
//!
//! As the primary device Sigmo keeps the storage service itself (`local`): it creates it when the account has none
//! (or replaces data that does not decrypt with the account's keys), creates the records of contacts, groups and
//! the account that are missing, and fills in profile keys, numbers and PNIs that contact records lack. Linked
//! devices take groups, profile keys and chat state from there.

pub mod crypto;
pub mod records;
pub mod wire;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use presage::libsignal_service::prelude::ProtobufMessage;
use presage::libsignal_service::proto::{
    manifest_record, sync_message, ContactRecord, ManifestRecord, StorageItem, StorageManifest, WriteOperation,
};
use presage::libsignal_service::zkgroup::profiles::ProfileKey;
use presage::store::ContentsStore;
use rand::Rng;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::core::Core;
use crate::service::ManifestAnswer;
use crate::timeline::{now_ms, Timeline};
use crypto::StorageKey;
pub use records::{ChatState, Field};

/// Records read per request.
const READ_CHUNK: usize = 100;
/// Writes refused because another device wrote first are retried this often (each after reading its changes).
const WRITE_ATTEMPTS: usize = 4;
/// Local changes are written after this pause, so that a few quick changes make one write.
const WRITE_DELAY: Duration = Duration::from_millis(1500);
/// Without a notice from another device, the manifest is checked again after this long (on `queue_empty`).
const REFRESH_MS: i64 = 6 * 3600 * 1000;

const KV_MANIFEST: &str = "storage.manifest";
const KV_VERSION: &str = "storage.version";
const KV_KEY: &str = "storage.key";
const KV_CHECKED: &str = "storage.checked";
/// The account's `notifyForCallsIfMuted` as changed here, until written (see `account_calls_when_muted`).
const KV_CALLS_WHEN_MUTED: &str = "opt.calls_when_muted";

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

mod local;

/// Whether this device is the account's primary device (`Some(true)`), a linked one (`Some(false)`), or there is
/// no account.
fn primary(core: &Core) -> Option<bool> {
    match core.db.borrow().kv_get("primary").ok().flatten().as_deref() {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

fn is_secondary(core: &Core) -> bool {
    primary(core) == Some(false)
}

// ------------------------------------------------------------------------------------------------ scheduling

/// Starts a sync in the background, or has the running one go again when it is done. `report`: the sync is
/// announced as phase `groups` (first read, `request_sync`); routine syncs only report when they fail to read
/// for the first time.
pub fn schedule(core: &Rc<Core>, report: bool) {
    if primary(core).is_none() || !core.registered() {
        return;
    }
    if report {
        core.storage_report.set(true);
    }
    if core.storage_running.replace(true) {
        core.storage_again.set(true);
        return;
    }
    let core = core.clone();
    tokio::task::spawn_local(async move {
        loop {
            core.storage_again.set(false);
            run(&core).await;
            if !core.storage_again.get() {
                break;
            }
        }
        core.storage_running.set(false);
    });
}

/// A local change waits to be written (chat state; on the primary device also new contacts, groups and profile
/// keys): one sync after a short pause, when there is something to write.
pub fn schedule_write(core: &Rc<Core>) {
    if primary(core).is_none() || core.storage_write_due.replace(true) {
        return;
    }
    let core = core.clone();
    tokio::task::spawn_local(async move {
        tokio::time::sleep(WRITE_DELAY).await;
        core.storage_write_due.set(false);
        let due = has_pending(core.db.borrow().conn()) || (primary(&core) == Some(true) && local::outdated(&core).await);
        if due {
            schedule(&core, false);
        }
    });
}

/// On `queue_empty`: reads when nothing is mirrored yet or the last sync is long ago, writes what is pending.
pub fn on_queue_empty(core: &Rc<Core>) {
    let Some(primary) = primary(core) else { return };
    let (version, checked, pending) = {
        let db = core.db.borrow();
        let conn = db.conn();
        (mirror_version(conn), kv_i64(conn, KV_CHECKED), has_pending(conn))
    };
    if version == 0 || pending || now_ms() - checked >= REFRESH_MS {
        schedule(core, version == 0);
    } else if primary {
        schedule_write(core);
    }
}

/// Until the first read of a newly linked device is done (or failed), the chat state (muted chats) is not known
/// yet: messages are stored, but not announced as notifications.
pub fn state_unknown(core: &Core) -> bool {
    if !is_secondary(core) {
        return false;
    }
    let db = core.db.borrow();
    if kv_i64(db.conn(), KV_CHECKED) > 0 {
        return false;
    }
    let state = crate::sync::state_json(db.conn())["groups"]["state"].as_str().unwrap_or("none").to_owned();
    matches!(state.as_str(), "none" | "running")
}

/// Runs one sync now (the demo fills its account with it).
pub(crate) async fn sync_now(core: &Rc<Core>) {
    core.storage_report.set(true);
    run(core).await;
}

async fn run(core: &Rc<Core>) {
    let epoch = core.epoch.get();
    // The phase `groups` is what a linked device took over; the primary device has nothing to take over.
    let secondary = is_secondary(core);
    let report = (core.storage_report.replace(false) || mirror_version(core.db.borrow().conn()) == 0) && secondary;
    if report {
        crate::sync::set(core, "groups", "running", None, None);
    }
    let result = Box::pin(sync(core)).await;
    if core.epoch.get() != epoch {
        return;
    }
    match result {
        Ok(groups) => {
            let _ = core.db.borrow().kv_set(KV_CHECKED, &now_ms().to_string());
            if report {
                crate::sync::set(core, "groups", "done", Some(groups), None);
            }
        }
        Err(e) => {
            let e = format!("{e:#}");
            warn!(error = %e, "storage service sync failed");
            if e.contains("unauthorized") {
                crate::account::check_authorized(core).await;
            }
            let never_read = kv_i64(core.db.borrow().conn(), KV_CHECKED) == 0;
            if report || (never_read && secondary) {
                crate::sync::set(core, "groups", "failed", None, Some(&e));
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------------ sync

/// The manifest as mirrored: version, plaintext, record IKM.
struct Manifest {
    version: u64,
    plain: Vec<u8>,
    record_ikm: Vec<u8>,
    /// Identifiers of the records Sigmo reads, with their kind.
    tracked: Vec<(Vec<u8>, i32)>,
}

impl Manifest {
    /// A manifest without records at `version`, with a new record key.
    fn empty(version: u64) -> Self {
        let record_ikm: [u8; 32] = rand::rng().random();
        let plain = ManifestRecord { version, source_device: 0, identifiers: Vec::new(), record_ikm: record_ikm.to_vec() }
            .encode_to_vec();
        Self { version, plain, record_ikm: record_ikm.to_vec(), tracked: Vec::new() }
    }

    fn parse(version: u64, plain: Vec<u8>) -> Result<Self> {
        let m = ManifestRecord::decode(plain.as_slice()).context("invalid storage manifest")?;
        let tracked = m
            .identifiers
            .into_iter()
            .filter(|id| records::is_tracked(id.r#type))
            .map(|id| (id.raw, id.r#type))
            .collect();
        Ok(Self { version, plain, record_ikm: m.record_ikm, tracked })
    }
}

/// One sync: read the changes, then write the pending chat state. Returns the number of groups in the mirror.
async fn sync(core: &Rc<Core>) -> Result<usize> {
    let epoch = core.epoch.get();
    let net = core.net()?;
    let storage = net.storage().await?;
    let keys = net.storage_keys(&core.store).await?;
    let mut key = {
        let fp = core.db.borrow().kv_get(KV_KEY)?.unwrap_or_default();
        keys.iter().copied().find(|k| fingerprint(k) == fp).unwrap_or(keys[0])
    };
    let primary = primary(core) == Some(true);
    for attempt in 0..WRITE_ATTEMPTS {
        let known = mirror_version(core.db.borrow().conn());
        // A new storage service: nothing to read, every record is written (replacing all there is when `clear`).
        let mut clear = false;
        let manifest = match storage.manifest(known).await? {
            ManifestAnswer::Unchanged => mirrored_manifest(core)?,
            ManifestAnswer::Absent if primary => {
                info!("the account has no storage service data, creating it");
                key = keys[0];
                forget_mirror(core)?;
                Manifest::empty(0)
            }
            ManifestAnswer::Absent => {
                info!("the account has no storage service data");
                return Ok(0);
            }
            ManifestAnswer::Manifest(m) => match decrypt_manifest(&keys, &m) {
                Ok((k, plain)) => {
                    key = k;
                    let manifest = Manifest::parse(m.version, plain)?;
                    read_changes(core, &storage, &key, manifest).await?
                }
                // Data of an earlier registration (its keys are gone): the primary device starts it over.
                Err(e) if primary => {
                    warn!(error = %e, version = m.version, "the storage service data is unreadable, replacing it");
                    key = keys[0];
                    forget_mirror(core)?;
                    clear = true;
                    Manifest::empty(m.version)
                }
                Err(e) => return Err(e),
            },
        };
        if core.epoch.get() != epoch {
            bail!("account changed");
        }
        let device = net.account().device_id;
        let own = if primary { local::changes(core, &manifest).await? } else { local::Changes::default() };
        match write(core, &storage, &key, &manifest, device, own, clear).await? {
            Written::Conflict => debug!(attempt, "storage service changed meanwhile, reading again"),
            Written::Done | Written::Nothing => return Ok(count_groups(core.db.borrow().conn())),
        }
    }
    Err(anyhow!("storage service: too many concurrent changes"))
}

/// Tells the account's key candidates apart in the mirror (a value derived from the key, not the key).
fn fingerprint(key: &StorageKey) -> String {
    hex::encode(&StorageKey::from_master_key(&key.0).0[..8])
}

fn decrypt_manifest(keys: &[StorageKey], m: &StorageManifest) -> Result<(StorageKey, Vec<u8>)> {
    for k in keys {
        if let Ok(plain) = k.decrypt_manifest(m.version, &m.value) {
            return Ok((*k, plain));
        }
    }
    bail!("the storage manifest does not decrypt with the account's keys")
}

fn mirrored_manifest(core: &Core) -> Result<Manifest> {
    let db = core.db.borrow();
    let plain = b64().decode(db.kv_get(KV_MANIFEST)?.unwrap_or_default())?;
    Manifest::parse(mirror_version(db.conn()), plain)
}

/// A record as mirrored.
struct Row {
    raw_id: Vec<u8>,
    kind: i32,
    thread: Option<String>,
    record: Vec<u8>,
    state: ChatState,
}

/// Reads the records that are new in `manifest`, stores the new mirror and applies the changes.
async fn read_changes(core: &Rc<Core>, storage: &crate::net::Storage, key: &StorageKey, manifest: Manifest) -> Result<Manifest> {
    let known = known_ids(core.db.borrow().conn())?;
    let listed: HashSet<&[u8]> = manifest.tracked.iter().map(|(raw, _)| raw.as_slice()).collect();
    let kinds: HashMap<&[u8], i32> = manifest.tracked.iter().map(|(raw, k)| (raw.as_slice(), *k)).collect();
    let new: Vec<Vec<u8>> = manifest.tracked.iter().filter(|(raw, _)| !known.contains(raw)).map(|(raw, _)| raw.clone()).collect();
    let gone: Vec<Vec<u8>> = known.iter().filter(|raw| !listed.contains(raw.as_slice())).cloned().collect();

    let mut rows = Vec::new();
    let mut parsed = Vec::new();
    for chunk in new.chunks(READ_CHUNK) {
        // A failed chunk fails the sync: a partial read must not look complete.
        for item in storage.read(chunk.to_vec()).await? {
            let Some(&kind) = kinds.get(item.key.as_slice()) else { continue };
            let plain = key.decrypt_item(&item.key, &manifest.record_ikm, &item.value)?;
            let p = records::parse(&plain)?;
            rows.push(Row { raw_id: item.key, kind, thread: p.thread.clone(), record: plain, state: p.state });
            parsed.push((kind, p));
        }
    }
    let missing = new.len() - rows.len();
    info!(version = manifest.version, new = rows.len(), gone = gone.len(), missing, "storage service read");
    save_read(&core.db.borrow(), &gone, &rows, &manifest, key)?;
    apply(core, parsed, known.is_empty()).await;
    Ok(manifest)
}

/// Applies records that are new in the mirror: groups, contacts (names, numbers, profile keys), chat state.
/// `first`: the mirror was empty, every group is mirrored into the timeline; later only groups fetched now.
async fn apply(core: &Rc<Core>, parsed: Vec<(i32, records::Parsed)>, first: bool) {
    let groups: Vec<[u8; 32]> = parsed.iter().filter_map(|(_, p)| p.group).collect();
    let fetched = if groups.is_empty() { Vec::new() } else { fetch_unknown_groups(core, &groups).await };
    if first && !groups.is_empty() {
        crate::groups::sync_all_from_store(core).await;
    } else {
        for mk in &fetched {
            crate::groups::refresh_from_store(core, mk).await;
        }
    }
    let contacts: Vec<&ContactRecord> = parsed.iter().filter_map(|(_, p)| p.contact.as_ref()).collect();
    if !contacts.is_empty() {
        apply_contacts(core, &contacts).await;
    }
    if let Some(keep) = parsed.iter().find_map(|(_, p)| p.keep_muted_archived) {
        let _ = core.db.borrow().kv_set(crate::timeline::KV_KEEP_MUTED_ARCHIVED, if keep { "1" } else { "0" });
    }
    // The account record carries the option `calls_when_muted`.
    if parsed.iter().any(|(kind, _)| *kind == records::ACCOUNT) {
        core.emit.emit("options", crate::options::current(core).to_json());
    }
    let mut changed = 0usize;
    for (kind, p) in &parsed {
        let Some(thread) = &p.thread else { continue };
        let change = crate::chat_state::Change {
            muted_until: (*kind != records::ACCOUNT).then_some(p.state.muted_until),
            archived: Some(p.state.archived),
            blocked: (*kind != records::ACCOUNT).then_some(p.state.blocked),
        };
        match crate::chat_state::apply(core, thread, change, crate::chat_state::Origin::Remote) {
            Ok(true) => changed += 1,
            Ok(false) => {}
            Err(e) => warn!(%thread, error = %e, "cannot apply chat state from the storage service"),
        }
    }
    debug!(records = parsed.len(), changed, "storage records applied");
}

/// Groups listed in the storage service that the store does not know yet are fetched from the group server.
/// Returns the master keys of the groups fetched.
async fn fetch_unknown_groups(core: &Rc<Core>, master_keys: &[[u8; 32]]) -> Vec<[u8; 32]> {
    let Ok(net) = core.net() else { return Vec::new() };
    let mut gs = None;
    let mut fetched = Vec::new();
    let mut not_member = 0usize;
    for mk in master_keys {
        let known = core.store.group(*mk).await.ok().flatten().is_some() || core.store.is_group_left(*mk).await.unwrap_or(false);
        if known {
            continue;
        }
        if gs.is_none() {
            match net.groups().await {
                Ok(g) => gs = Some(g),
                Err(e) => {
                    warn!(error = %e, "no group server");
                    return fetched;
                }
            }
        }
        let Some(gs) = gs.as_mut() else { return fetched };
        match gs.fetch(mk).await {
            Ok(group) => {
                match core.store.save_group(*mk, group).await {
                    Ok(()) => fetched.push(*mk),
                    Err(e) => warn!(error = %e, "cannot store a group"),
                }
            }
            // The group server refuses groups the account has left or is only invited to.
            Err(e) if e.to_string() == "forbidden" => {
                let _ = core.store.mark_group_left(*mk).await;
                not_member += 1;
            }
            Err(e) => warn!(error = %e, "cannot fetch a group listed in the storage service"),
        }
    }
    if !fetched.is_empty() || not_member > 0 {
        info!(fetched = fetched.len(), not_member, "groups from the storage service");
    }
    fetched
}

/// A name of first and last name, without empty parts.
fn full_name(given: &str, family: &str) -> String {
    format!("{} {}", given.trim(), family.trim()).trim().to_owned()
}

/// Fields of a contact record for the timeline: (aci, name, profile name, number, username, profile key).
/// `None` for records without ACI and contacts hidden on the primary device.
pub(crate) fn contact_fields(r: &ContactRecord) -> Option<(String, String, String, String, String, Option<[u8; 32]>)> {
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

async fn apply_contacts(core: &Rc<Core>, records: &[&ContactRecord]) {
    let me = core.db.borrow().self_aci().to_owned();
    let mut fetch = Vec::new();
    let mut changed_threads = Vec::new();
    let (mut applied, mut with_name, mut with_profile_name) = (0usize, 0usize, 0usize);
    for r in records {
        let Some((aci, name, profile_name, number, username, key)) = contact_fields(r) else { continue };
        if aci == me {
            continue;
        }
        applied += 1;
        with_name += usize::from(!name.is_empty());
        with_profile_name += usize::from(!profile_name.is_empty());
        if let Some(k) = key {
            if let Ok(uuid) = Uuid::parse_str(&aci) {
                let mut store = core.store.clone();
                if let Err(e) = store.upsert_profile_key(&uuid, ProfileKey::create(k)).await {
                    warn!(error = %e, "cannot store profile key");
                }
            }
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

enum Written {
    Nothing,
    Done,
    Conflict,
}

/// Writes the pending chat state into the records of its chats, and the records the primary device creates or
/// fills in (`own`), as manifest version `manifest.version + 1`. `clear`: the new manifest replaces everything on
/// the service.
async fn write(
    core: &Rc<Core>,
    storage: &crate::net::Storage,
    key: &StorageKey,
    manifest: &Manifest,
    device: u32,
    own: local::Changes,
    clear: bool,
) -> Result<Written> {
    let now = now_ms();
    let (replaced, snapshot, settled) = {
        let db = core.db.borrow();
        let pending = pending(db.conn())?;
        if pending.is_empty() && own.is_empty() && !clear {
            return Ok(Written::Nothing);
        }
        let snapshot = pending.iter().map(|p| p.2).max().unwrap_or(0);
        let mut by_thread: HashMap<String, Vec<Field>> = HashMap::new();
        for (thread, field, _) in &pending {
            by_thread.entry(thread.clone()).or_default().push(*field);
        }
        let mut replaced = Vec::new();
        let mut settled = Vec::new();
        // Records the primary device fills in now get the chat state in the same write.
        let mut filled: HashMap<Vec<u8>, Row> = own.replaced.into_iter().collect();
        for (thread, fields) in &by_thread {
            let rows = rows_of(db.conn(), thread)?;
            if rows.is_empty() {
                // A record created now is built from the current state.
                if own.created.iter().any(|r| r.thread.as_deref() == Some(thread.as_str())) {
                    settled.push((thread.clone(), fields.clone()));
                } else {
                    debug!(%thread, "no storage record yet, the change stays pending");
                }
                continue;
            }
            let local = local_state(&db, thread)?;
            for row in rows {
                let base = filled.remove(&row.raw_id);
                let (record, state) = match &base {
                    Some(b) => (&b.record, b.state),
                    None => (&row.record, row.state),
                };
                if base.is_none() && records::holds(row.kind, &state, fields, &local, now) {
                    continue;
                }
                let record = records::patch(row.kind, record, fields, &local)?;
                let state = records::parse(&record)?.state;
                let new_id: [u8; 16] = rand::rng().random();
                replaced.push((row.raw_id.clone(), Row { raw_id: new_id.to_vec(), kind: row.kind, thread: row.thread, record, state }));
            }
            settled.push((thread.clone(), fields.clone()));
        }
        replaced.extend(filled);
        (replaced, snapshot, settled)
    };
    let created = own.created;
    if replaced.is_empty() && created.is_empty() && !clear {
        clear_pending(core.db.borrow().conn(), &settled, snapshot)?;
        return Ok(Written::Nothing);
    }

    let version = manifest.version + 1;
    let old: HashSet<&[u8]> = replaced.iter().map(|(old, _)| old.as_slice()).collect();
    let mut m = wire::Message::parse(&manifest.plain)?;
    m.set_varint(1, version);
    m.set_varint(3, u64::from(device));
    m.retain_bytes(2, |id| {
        manifest_record::Identifier::decode(id).map_or(true, |id| !old.contains(id.raw.as_slice()))
    });
    let new_rows: Vec<&Row> = replaced.iter().map(|(_, row)| row).chain(created.iter()).collect();
    for row in &new_rows {
        m.push_bytes(2, &manifest_record::Identifier { raw: row.raw_id.clone(), r#type: row.kind }.encode_to_vec());
    }
    let plain = m.encode();
    let op = WriteOperation {
        manifest: Some(StorageManifest { version, value: key.encrypt_manifest(version, &plain) }),
        insert_item: new_rows
            .iter()
            .map(|row| StorageItem {
                key: row.raw_id.clone(),
                value: key.encrypt_item(&row.raw_id, &manifest.record_ikm, &row.record),
            })
            .collect(),
        delete_key: if clear { Vec::new() } else { replaced.iter().map(|(old, _)| old.clone()).collect() },
        clear_all: clear,
    };
    if storage.write(op).await?.is_some() {
        return Ok(Written::Conflict);
    }
    let written = Manifest::parse(version, plain)?;
    {
        let db = core.db.borrow();
        let gone: Vec<Vec<u8>> = replaced.iter().map(|(old, _)| old.clone()).collect();
        let (changed, new) = (replaced.len(), created.len());
        let rows: Vec<Row> = replaced.into_iter().map(|(_, row)| row).chain(created).collect();
        save_read(&db, &gone, &rows, &written, key)?;
        clear_pending(db.conn(), &settled, snapshot)?;
        info!(version, changed, new, "storage service written");
    }
    // The other devices read the manifest when told to.
    let fetch = sync_message::FetchLatest { r#type: Some(sync_message::fetch_latest::Type::StorageManifest.into()) };
    if let Err(e) = crate::send::queue_sync(core, sync_message::Content::FetchLatest(fetch)) {
        warn!(error = %e, "cannot tell the other devices about the storage change");
    }
    Ok(Written::Done)
}

// ---------------------------------------------------------------------------------------------- mirror (db)

fn kv_i64(conn: &Connection, k: &str) -> i64 {
    crate::timeline::kv_get(conn, k).ok().flatten().and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn mirror_version(conn: &Connection) -> u64 {
    kv_i64(conn, KV_VERSION).max(0) as u64
}

fn known_ids(conn: &Connection) -> Result<HashSet<Vec<u8>>> {
    let mut stmt = conn.prepare("SELECT raw_id FROM storage_records")?;
    let ids = stmt.query_map([], |r| r.get::<_, Vec<u8>>(0))?.collect::<Result<HashSet<_>, _>>()?;
    Ok(ids)
}

fn count_groups(conn: &Connection) -> usize {
    conn.query_row("SELECT count(*) FROM storage_records WHERE kind = ?1", [records::GROUP_V2], |r| r.get::<_, i64>(0))
        .map_or(0, |n| n as usize)
}

fn rows_of(conn: &Connection, thread: &str) -> Result<Vec<Row>> {
    let mut stmt = conn.prepare(
        "SELECT raw_id, kind, record, muted_until, archived, blocked FROM storage_records WHERE thread = ?1",
    )?;
    let rows = stmt
        .query_map([thread], |r| {
            let (kind, record): (i32, Vec<u8>) = (r.get(1)?, r.get(2)?);
            let calls_when_muted = records::notify_for_calls_if_muted(kind, &record) == Some(true);
            Ok(Row {
                raw_id: r.get(0)?,
                kind,
                thread: Some(thread.to_owned()),
                record,
                state: ChatState { muted_until: r.get(3)?, archived: r.get(4)?, blocked: r.get(5)?, calls_when_muted },
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Replaces records `gone` by `rows` and stores `manifest` as the mirrored one, in one transaction.
fn save_read(db: &Timeline, gone: &[Vec<u8>], rows: &[Row], manifest: &Manifest, key: &StorageKey) -> Result<()> {
    let tx = db.conn().unchecked_transaction()?;
    for raw in gone {
        tx.execute("DELETE FROM storage_records WHERE raw_id = ?1", [raw])?;
    }
    for r in rows {
        tx.execute(
            "INSERT OR REPLACE INTO storage_records (raw_id, kind, thread, record, muted_until, archived, blocked)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![r.raw_id, r.kind, r.thread, r.record, r.state.muted_until, r.state.archived, r.state.blocked],
        )?;
    }
    for (k, v) in [
        (KV_MANIFEST, b64().encode(&manifest.plain)),
        (KV_VERSION, manifest.version.to_string()),
        (KV_KEY, fingerprint(key)),
    ] {
        tx.execute("INSERT INTO kv (k, v) VALUES (?1, ?2) ON CONFLICT (k) DO UPDATE SET v = excluded.v", params![k, v])?;
    }
    tx.commit()?;
    Ok(())
}

/// A new registration of this device (linked or registered again): what it knew of the storage service belongs to
/// the old one, local changes included.
pub(crate) fn forget_device_state(db: &Timeline) -> Result<()> {
    db.conn().execute_batch(&format!(
        "DELETE FROM storage_records; DELETE FROM storage_pending;
         DELETE FROM kv WHERE k IN ('{KV_MANIFEST}', '{KV_VERSION}', '{KV_KEY}', '{KV_CHECKED}')"
    ))?;
    Ok(())
}

/// Drops the mirror (records and manifest); pending local changes stay.
fn forget_mirror(core: &Core) -> Result<()> {
    let db = core.db.borrow();
    db.conn().execute_batch(&format!(
        "DELETE FROM storage_records; DELETE FROM kv WHERE k IN ('{KV_MANIFEST}', '{KV_VERSION}', '{KV_KEY}')"
    ))?;
    Ok(())
}

fn has_pending(conn: &Connection) -> bool {
    conn.query_row("SELECT 1 FROM storage_pending LIMIT 1", [], |_| Ok(())).optional().ok().flatten().is_some()
}

fn pending(conn: &Connection) -> Result<Vec<(String, Field, i64)>> {
    let mut stmt = conn.prepare("SELECT thread, field, seq FROM storage_pending")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows.into_iter().filter_map(|(t, f, s)| Some((t, Field::parse(&f)?, s))).collect())
}

/// Removes the pending entries that were written (entries changed again meanwhile have a newer `seq`).
fn clear_pending(conn: &Connection, settled: &[(String, Vec<Field>)], snapshot: i64) -> Result<()> {
    for (thread, fields) in settled {
        for f in fields {
            conn.execute(
                "DELETE FROM storage_pending WHERE thread = ?1 AND field = ?2 AND seq <= ?3",
                params![thread, f.name(), snapshot],
            )?;
        }
    }
    Ok(())
}

/// Notes a local change of `fields` of `thread` for the next write.
pub(crate) fn mark_pending(db: &Timeline, thread: &str, fields: &[Field]) -> Result<()> {
    for f in fields {
        db.conn().execute(
            "INSERT INTO storage_pending (thread, field, seq)
             VALUES (?1, ?2, (SELECT coalesce(max(seq), 0) + 1 FROM storage_pending))
             ON CONFLICT (thread, field) DO UPDATE SET seq = excluded.seq",
            params![thread, f.name()],
        )?;
    }
    Ok(())
}

/// Whether a local change of `field` of `thread` is not written yet.
pub(crate) fn is_pending(db: &Timeline, thread: &str, field: Field) -> bool {
    pending_field(db.conn(), thread, field)
}

fn pending_field(conn: &Connection, thread: &str, field: Field) -> bool {
    conn.query_row("SELECT 1 FROM storage_pending WHERE thread = ?1 AND field = ?2", params![thread, field.name()], |_| Ok(()))
        .optional()
        .ok()
        .flatten()
        .is_some()
}

/// Whether a mention of the user notifies in the muted chat `thread`, as the storage service record of the chat
/// says (no record: yes, as in Signal).
pub(crate) fn mentions_notify_when_muted(db: &Timeline, thread: &str) -> bool {
    let record: Option<Vec<u8>> = db
        .conn()
        .query_row("SELECT record FROM storage_records WHERE thread = ?1 AND kind = ?2", params![thread, records::GROUP_V2], |r| r.get(0))
        .optional()
        .ok()
        .flatten();
    record.is_none_or(|r| records::mentions_notify_when_muted(&r))
}

/// Whether a call rings in the muted chat `thread` (Signal: `notifyForCallsIfMuted` of the chat's record, unset
/// there the account's setting, unset there no).
pub(crate) fn calls_ring_when_muted(db: &Timeline, thread: &str) -> bool {
    let record = |thread: &str, kind: i32| -> Option<Vec<u8>> {
        db.conn()
            .query_row("SELECT record FROM storage_records WHERE thread = ?1 AND kind = ?2", params![thread, kind], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    };
    let kind = if thread.starts_with("g:") { records::GROUP_V2 } else { records::CONTACT };
    record(thread, kind)
        .and_then(|r| records::notify_for_calls_if_muted(kind, &r))
        .unwrap_or_else(|| account_calls_when_muted(db.conn()))
}

/// The account's setting whether calls ring in muted chats (`notifyForCallsIfMuted` of the account record; changed
/// here and not written yet: the local value, kept in `kv` as option `calls_when_muted`).
pub(crate) fn account_calls_when_muted(conn: &Connection) -> bool {
    if pending_field(conn, crate::ids::SELF_THREAD, Field::CallsWhenMuted) {
        return crate::timeline::kv_get(conn, KV_CALLS_WHEN_MUTED).ok().flatten().as_deref() == Some("1");
    }
    conn.query_row(
        "SELECT record FROM storage_records WHERE thread = ?1 AND kind = ?2",
        params![crate::ids::SELF_THREAD, records::ACCOUNT],
        |r| r.get::<_, Vec<u8>>(0),
    )
    .optional()
    .ok()
    .flatten()
    .and_then(|r| records::notify_for_calls_if_muted(records::ACCOUNT, &r))
    .unwrap_or(false)
}

/// Changes the account's setting whether calls ring in muted chats; the next write takes it to the account record.
pub(crate) fn set_account_calls_when_muted(core: &Rc<Core>, on: bool) -> Result<()> {
    {
        let db = core.db.borrow();
        db.kv_set(KV_CALLS_WHEN_MUTED, if on { "1" } else { "0" })?;
        mark_pending(&db, crate::ids::SELF_THREAD, &[Field::CallsWhenMuted])?;
    }
    schedule_write(core);
    Ok(())
}

/// The chat state of `thread` as stored here (a chat without thread row is neither muted nor archived).
pub(crate) fn local_state(db: &Timeline, thread: &str) -> Result<ChatState> {
    let row: Option<(i64, bool, bool)> = db
        .conn()
        .query_row("SELECT muted_until, archived, blocked FROM threads WHERE id = ?1", [thread], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    let (muted_until, archived, thread_blocked) = row.unwrap_or_default();
    let blocked = match thread.strip_prefix("c:") {
        Some(aci) => db.contact_blocked(aci)?,
        None => thread_blocked,
    };
    let calls_when_muted = thread == crate::ids::SELF_THREAD && account_calls_when_muted(db.conn());
    Ok(ChatState { muted_until, archived, blocked, calls_when_muted })
}

#[cfg(test)]
mod tests;

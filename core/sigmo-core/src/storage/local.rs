// SPDX-License-Identifier: AGPL-3.0-or-later
//! The primary device's part of the storage service: records Sigmo creates for contacts, groups and the account
//! when there are none, and the fields it keeps current in existing ones (contact records: profile key, number,
//! PNI; the account record: profile key, name, options). Everything else in a record stays as it is.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use anyhow::Result;
use presage::libsignal_service::prelude::ProtobufMessage;
use presage::libsignal_service::proto::{storage_record, AccountRecord, ContactRecord, GroupV2Record, StorageRecord};
use presage::libsignal_service::protocol::ServiceId;
use presage::store::ContentsStore;
use rand::Rng;
use rusqlite::params;
use uuid::Uuid;

use super::records::{self, muted_to_storage, ChatState};
use super::{wire, Manifest, Row};
use crate::core::Core;
use crate::ids;
use crate::timeline::PNI_PREFIX;

/// Records to add and records to replace (old raw id, new row) in the next write.
#[derive(Default)]
pub(super) struct Changes {
    pub created: Vec<Row>,
    pub replaced: Vec<(Vec<u8>, Row)>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.created.is_empty() && self.replaced.is_empty()
    }
}

/// Whether the primary device has records to create or fields to fill in (local data only, no network).
pub(super) async fn outdated(core: &Rc<Core>) -> bool {
    match mirrored(core).map(|m| (m.version, m.rows)) {
        Ok((version, rows)) if version > 0 => changes_for(core, rows).await.is_ok_and(|c| !c.is_empty()),
        // Nothing mirrored yet: the next sync creates the storage service or reads it first.
        _ => true,
    }
}

/// The records the primary device creates or fills in on top of `manifest` (its records are the mirror).
pub(super) async fn changes(core: &Rc<Core>, manifest: &Manifest) -> Result<Changes> {
    let listed: HashSet<&[u8]> = manifest.tracked.iter().map(|(raw, _)| raw.as_slice()).collect();
    let rows = mirrored(core)?.rows.into_iter().filter(|r| listed.contains(r.raw_id.as_slice())).collect();
    changes_for(core, rows).await
}

struct Mirror {
    version: u64,
    rows: Vec<Row>,
}

fn mirrored(core: &Core) -> Result<Mirror> {
    let db = core.db.borrow();
    let conn = db.conn();
    let mut stmt = conn.prepare("SELECT raw_id, kind, thread, record FROM storage_records")?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Row { raw_id: r.get(0)?, kind: r.get(1)?, thread: r.get(2)?, record: r.get(3)?, state: ChatState::default() })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Mirror { version: super::mirror_version(conn), rows })
}

/// A contact as the timeline knows it.
struct Contact {
    aci: Uuid,
    number: String,
    username: String,
    pni: Option<Uuid>,
    blocked: bool,
    /// Chat state when there is a chat (who has a chat with us is accepted: `whitelisted`).
    chat: Option<(i64, bool)>,
}

/// A group the account is a member of.
struct Group {
    thread: String,
    master_key: Vec<u8>,
    state: ChatState,
}

/// What the account record says about the user.
struct Account {
    given_name: String,
    family_name: String,
    username: String,
    note_to_self_archived: bool,
    options: crate::options::Options,
}

fn local_data(core: &Core) -> Result<(Vec<Contact>, Vec<Group>, Account)> {
    let db = core.db.borrow();
    let conn = db.conn();
    let me = db.self_aci().to_owned();
    let mut stmt = conn.prepare(
        "SELECT c.aci, c.number, c.username, c.pni, c.blocked, t.muted_until, t.archived
         FROM contacts c LEFT JOIN threads t ON t.id = 'c:' || c.aci",
    )?;
    let contacts = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, bool>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, Option<bool>>(6)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|(aci, ..)| *aci != me && !aci.starts_with(PNI_PREFIX))
        .filter_map(|(aci, number, username, pni, blocked, muted, archived)| {
            let pni = pni.strip_prefix(PNI_PREFIX).and_then(|p| Uuid::parse_str(p).ok());
            let chat = muted.map(|m| (m, archived.unwrap_or(false)));
            Some(Contact { aci: Uuid::parse_str(&aci).ok()?, number, username, pni, blocked, chat })
        })
        .collect();
    let mut stmt = conn.prepare(
        "SELECT id, master_key, muted_until, archived, blocked FROM threads
         WHERE kind = 'group' AND master_key IS NOT NULL AND left_group = 0 AND join_requested = 0",
    )?;
    let groups = stmt
        .query_map([], |r| {
            Ok(Group {
                thread: r.get(0)?,
                master_key: r.get(1)?,
                state: ChatState { muted_until: r.get(2)?, archived: r.get(3)?, blocked: r.get(4)?, ..Default::default() },
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let kv = |k: &str| db.kv_get(k).ok().flatten().unwrap_or_default();
    let note_to_self_archived = conn
        .query_row("SELECT archived FROM threads WHERE id = ?1", params![ids::SELF_THREAD], |r| r.get(0))
        .unwrap_or(false);
    let account = Account {
        given_name: kv("profile.given_name"),
        family_name: kv("profile.family_name"),
        username: kv("profile.username"),
        note_to_self_archived,
        options: crate::options::Options::load(conn),
    };
    Ok((contacts, groups, account))
}

fn encode(record: storage_record::Record) -> Vec<u8> {
    StorageRecord { record: Some(record) }.encode_to_vec()
}

fn new_row(kind: i32, thread: Option<String>, record: Vec<u8>) -> Result<Row> {
    let state = records::parse(&record)?.state;
    let raw_id: [u8; 16] = rand::rng().random();
    Ok(Row { raw_id: raw_id.to_vec(), kind, thread, record, state })
}

async fn changes_for(core: &Rc<Core>, rows: Vec<Row>) -> Result<Changes> {
    let (contacts, groups, account) = local_data(core)?;
    let own_key = core.net()?.profile_key().get_bytes().to_vec();
    let mut keys: HashMap<Uuid, Vec<u8>> = HashMap::new();
    for c in &contacts {
        if let Ok(Some(k)) = core.store.profile_key(&ServiceId::Aci(c.aci.into())).await {
            keys.insert(c.aci, k.get_bytes().to_vec());
        }
    }
    let mut out = Changes::default();
    let mut with_record: HashSet<String> = HashSet::new();
    let mut account_record = false;
    for row in rows {
        match row.kind {
            records::CONTACT => {
                let Ok(StorageRecord { record: Some(storage_record::Record::Contact(r)) }) =
                    StorageRecord::decode(row.record.as_slice())
                else {
                    continue;
                };
                let Some(aci) = ids::aci_of(Some(&r.aci), Some(&r.aci_binary)) else { continue };
                with_record.insert(ids::contact_thread(&aci));
                let Some(c) = Uuid::parse_str(&aci).ok().and_then(|u| contacts.iter().find(|c| c.aci == u)) else {
                    continue;
                };
                if let Some(record) = fill_contact(&row.record, &r, c, keys.get(&c.aci))? {
                    out.replaced.push((row.raw_id, new_row(row.kind, row.thread, record)?));
                }
            }
            records::GROUP_V2 => {
                if let Some(t) = row.thread {
                    with_record.insert(t);
                }
            }
            records::ACCOUNT => {
                account_record = true;
                if let Some(record) = fill_account(&row.record, &account, &own_key)? {
                    out.replaced.push((row.raw_id, new_row(row.kind, row.thread, record)?));
                }
            }
            _ => {}
        }
    }
    for c in &contacts {
        let thread = ids::contact_thread(&c.aci.to_string());
        let key = keys.get(&c.aci);
        // Someone the account knows nothing about is not worth a record.
        if with_record.contains(&thread) || (key.is_none() && c.number.is_empty() && c.chat.is_none() && !c.blocked) {
            continue;
        }
        let (muted, archived) = c.chat.unwrap_or_default();
        let record = ContactRecord {
            aci: c.aci.to_string(),
            aci_binary: c.aci.as_bytes().to_vec(),
            e164: c.number.clone(),
            pni: c.pni.map(|p| p.to_string()).unwrap_or_default(),
            pni_binary: c.pni.map(|p| p.as_bytes().to_vec()).unwrap_or_default(),
            profile_key: key.cloned().unwrap_or_default(),
            username: c.username.clone(),
            blocked: c.blocked,
            whitelisted: c.chat.is_some(),
            archived,
            muted_until_timestamp: muted_to_storage(muted),
            ..Default::default()
        };
        out.created.push(new_row(records::CONTACT, Some(thread), encode(storage_record::Record::Contact(record)))?);
    }
    for g in &groups {
        if with_record.contains(&g.thread) {
            continue;
        }
        let record = GroupV2Record {
            master_key: g.master_key.clone(),
            blocked: g.state.blocked,
            whitelisted: true,
            archived: g.state.archived,
            muted_until_timestamp: muted_to_storage(g.state.muted_until),
            ..Default::default()
        };
        out.created.push(new_row(records::GROUP_V2, Some(g.thread.clone()), encode(storage_record::Record::GroupV2(record)))?);
    }
    if !account_record {
        let record = AccountRecord {
            profile_key: own_key,
            given_name: account.given_name,
            family_name: account.family_name,
            username: account.username,
            note_to_self_archived: account.note_to_self_archived,
            read_receipts: account.options.read_receipts,
            typing_indicators: account.options.typing_indicators,
            link_previews: account.options.link_previews,
            ..Default::default()
        };
        let thread = Some(ids::SELF_THREAD.to_owned());
        out.created.push(new_row(records::ACCOUNT, thread, encode(storage_record::Record::Account(record)))?);
    }
    Ok(out)
}

/// Patches the inner message (field `outer` of `StorageRecord`) of a record.
fn patch_inner(plain: &[u8], outer: u32, f: impl FnOnce(&mut wire::Message)) -> Result<Vec<u8>> {
    let mut msg = wire::Message::parse(plain)?;
    let mut inner = wire::Message::parse(msg.bytes_field(outer).unwrap_or_default())?;
    f(&mut inner);
    msg.set_bytes(outer, &inner.encode());
    Ok(msg.encode())
}

/// A contact record with the profile key, number and PNI the account knows, when it lacks them or has another
/// profile key (the contact changed it). `None`: nothing to change.
fn fill_contact(plain: &[u8], r: &ContactRecord, c: &Contact, key: Option<&Vec<u8>>) -> Result<Option<Vec<u8>>> {
    let key = key.filter(|k| **k != r.profile_key);
    let number = (!c.number.is_empty() && r.e164.is_empty()).then_some(&c.number);
    let pni = c.pni.filter(|_| r.pni.is_empty() && r.pni_binary.is_empty());
    if key.is_none() && number.is_none() && pni.is_none() {
        return Ok(None);
    }
    patch_inner(plain, 1, |m| {
        if let Some(k) = key {
            m.set_bytes(3, k);
        }
        if let Some(n) = number {
            m.set_bytes(2, n.as_bytes());
        }
        if let Some(p) = pni {
            m.set_bytes(15, p.to_string().as_bytes());
            m.set_bytes(26, p.as_bytes());
        }
    })
    .map(Some)
}

/// The account record with the current profile key, name and options, when they differ.
fn fill_account(plain: &[u8], a: &Account, own_key: &[u8]) -> Result<Option<Vec<u8>>> {
    let Ok(StorageRecord { record: Some(storage_record::Record::Account(r)) }) = StorageRecord::decode(plain) else {
        return Ok(None);
    };
    let o = &a.options;
    if r.profile_key == own_key
        && r.given_name == a.given_name
        && r.family_name == a.family_name
        && r.read_receipts == o.read_receipts
        && r.typing_indicators == o.typing_indicators
        && r.link_previews == o.link_previews
    {
        return Ok(None);
    }
    patch_inner(plain, 4, |m| {
        m.set_bytes(1, own_key);
        m.set_bytes(2, a.given_name.as_bytes());
        m.set_bytes(3, a.family_name.as_bytes());
        m.set_bool(6, o.read_receipts);
        m.set_bool(8, o.typing_indicators);
        m.set_bool(11, o.link_previews);
    })
    .map(Some)
}

// SPDX-License-Identifier: AGPL-3.0-or-later
//! The storage service of the demo: an encrypted manifest and items as on the real service, seeded with the
//! records of the primary device (`fixtures::storage_seed`). It refuses writes that do not follow the current
//! version, like the service, and checks that a write keeps manifest and items consistent. "The phone" changes
//! a chat's record with `demo {action:"phone_state"}` and tells the linked devices to fetch the manifest, as the
//! Signal apps do.

use std::collections::{HashMap, HashSet};

use anyhow::{anyhow, bail, Result};
use presage::libsignal_service::prelude::ProtobufMessage;
use presage::libsignal_service::proto::{
    manifest_record, sync_message, ManifestRecord, StorageItem, StorageManifest, SyncMessage, WriteOperation,
};
use presage::model::messages::Received;
use rand::Rng;

use super::{fixtures, Server};
use crate::service::ManifestAnswer;
use crate::storage::crypto::StorageKey;
use crate::storage::records::{self, ChatState, Field};
use crate::timeline::now_ms;

/// What the demo storage service holds.
#[derive(Default)]
pub(crate) struct Storage {
    manifest: Option<StorageManifest>,
    items: HashMap<Vec<u8>, Vec<u8>>,
}

/// Device id of the demo phone (the primary device).
const PHONE: u32 = 1;

impl Server {
    /// The storage key of the demo account (from its master key).
    pub fn storage_key(&self) -> StorageKey {
        StorageKey::from_master_key(&fixtures::seed_bytes(950))
    }

    pub fn storage_manifest(&self, known: u64) -> ManifestAnswer {
        match &self.storage.borrow().manifest {
            None => ManifestAnswer::Absent,
            Some(m) if m.version == known => ManifestAnswer::Unchanged,
            Some(m) => ManifestAnswer::Manifest(m.clone()),
        }
    }

    pub fn storage_read(&self, keys: &[Vec<u8>]) -> Vec<StorageItem> {
        let s = self.storage.borrow();
        keys.iter().filter_map(|k| Some(StorageItem { key: k.clone(), value: s.items.get(k)?.clone() })).collect()
    }

    pub fn storage_write(&self, op: WriteOperation) -> Result<Option<StorageManifest>> {
        let mut s = self.storage.borrow_mut();
        let current = s.manifest.as_ref().map_or(0, |m| m.version);
        let manifest = op.manifest.ok_or_else(|| anyhow!("storage write without manifest"))?;
        if manifest.version != current + 1 {
            return Ok(Some(s.manifest.clone().unwrap_or_default()));
        }
        // What a client must keep straight: deleted items exist, inserted ones are new, and the manifest lists
        // exactly the items there are afterwards.
        let mut keys: HashSet<Vec<u8>> = if op.clear_all { HashSet::new() } else { s.items.keys().cloned().collect() };
        for k in &op.delete_key {
            if !keys.remove(k) {
                bail!("storage write deletes an unknown item");
            }
        }
        for i in &op.insert_item {
            if !keys.insert(i.key.clone()) {
                bail!("storage write inserts an existing item");
            }
        }
        let plain = self.storage_key().decrypt_manifest(manifest.version, &manifest.value)?;
        let listed: HashSet<Vec<u8>> = ManifestRecord::decode(plain.as_slice())?.identifiers.into_iter().map(|i| i.raw).collect();
        if listed != keys {
            bail!("storage write: the manifest does not list the stored items");
        }
        if op.clear_all {
            s.items.clear();
        }
        for k in &op.delete_key {
            s.items.remove(k);
        }
        for i in op.insert_item {
            s.items.insert(i.key, i.value);
        }
        s.manifest = Some(manifest);
        Ok(None)
    }

    /// Replaces what the storage service holds (tests: no data, or data under another key).
    #[cfg(test)]
    pub(crate) fn set_storage(&self, manifest: Option<StorageManifest>) {
        *self.storage.borrow_mut() = Storage { manifest, items: HashMap::new() };
    }

    /// The primary device's records (`kind`, plaintext), as version 1.
    pub(crate) fn seed_storage(&self, records: Vec<(i32, Vec<u8>)>) {
        let key = self.storage_key();
        let ikm = fixtures::seed_bytes(951).to_vec();
        let mut items = HashMap::new();
        let mut identifiers = Vec::new();
        for (kind, plain) in records {
            let raw: [u8; 16] = rand::rng().random();
            items.insert(raw.to_vec(), key.encrypt_item(&raw, &ikm, &plain));
            identifiers.push(manifest_record::Identifier { raw: raw.to_vec(), r#type: kind });
        }
        let record = ManifestRecord { version: 1, source_device: PHONE, identifiers, record_ikm: ikm };
        let manifest = StorageManifest { version: 1, value: key.encrypt_manifest(1, &record.encode_to_vec()) };
        *self.storage.borrow_mut() = Storage { manifest: Some(manifest), items };
    }

    /// The current manifest and the plaintext of every record (for the phone and for tests).
    pub(crate) fn storage_records(&self) -> Result<(ManifestRecord, Vec<(Vec<u8>, i32, Vec<u8>)>)> {
        let key = self.storage_key();
        let s = self.storage.borrow();
        let m = s.manifest.as_ref().ok_or_else(|| anyhow!("no storage manifest"))?;
        let manifest = ManifestRecord::decode(key.decrypt_manifest(m.version, &m.value)?.as_slice())?;
        let mut out = Vec::new();
        for id in &manifest.identifiers {
            let blob = s.items.get(&id.raw).ok_or_else(|| anyhow!("manifest lists a missing item"))?;
            out.push((id.raw.clone(), id.r#type, key.decrypt_item(&id.raw, &manifest.record_ikm, blob)?));
        }
        Ok((manifest, out))
    }

    /// The phone mutes, unmutes, archives or unarchives a chat: a new record and manifest version, then a
    /// `FetchLatest` to the linked devices.
    pub(crate) fn phone_state(&self, thread: &str, muted_until: Option<i64>, archived: Option<bool>) -> Result<()> {
        let (mut manifest, all) = self.storage_records()?;
        let (old_id, kind, plain) = all
            .into_iter()
            .filter(|(_, kind, _)| records::is_tracked(*kind))
            .find(|(_, _, plain)| records::parse(plain).is_ok_and(|p| p.thread.as_deref() == Some(thread)))
            .ok_or_else(|| anyhow!("no storage record for {thread}"))?;
        let mut fields = Vec::new();
        let mut state = ChatState::default();
        if let Some(m) = muted_until {
            fields.push(Field::Muted);
            state.muted_until = m;
        }
        if let Some(a) = archived {
            fields.push(Field::Archived);
            state.archived = a;
        }
        let plain = records::patch(kind, &plain, &fields, &state)?;
        let new_id: [u8; 16] = rand::rng().random();
        manifest.identifiers.retain(|i| i.raw != old_id);
        manifest.identifiers.push(manifest_record::Identifier { raw: new_id.to_vec(), r#type: kind });
        manifest.version += 1;
        manifest.source_device = PHONE;
        let key = self.storage_key();
        {
            let mut s = self.storage.borrow_mut();
            s.items.remove(&old_id);
            s.items.insert(new_id.to_vec(), key.encrypt_item(&new_id, &manifest.record_ikm, &plain));
            s.manifest = Some(StorageManifest {
                version: manifest.version,
                value: key.encrypt_manifest(manifest.version, &manifest.encode_to_vec()),
            });
        }
        let fetch = sync_message::FetchLatest { r#type: Some(sync_message::fetch_latest::Type::StorageManifest.into()) };
        let body = SyncMessage { content: Some(sync_message::Content::FetchLatest(fetch)), ..Default::default() };
        self.push(Received::Content(Box::new(self.content(self.me, 1, now_ms() as u64, body.into()))));
        Ok(())
    }
}

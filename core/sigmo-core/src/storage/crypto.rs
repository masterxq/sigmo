// SPDX-License-Identifier: AGPL-3.0-or-later
//! Encryption of the storage service, returning plaintext bytes instead of decoded messages.
//!
//! Same scheme as `StorageService` in libsignal-service-rs (`src/storage_service.rs`, AGPL-3.0-or-later): every
//! blob is AES-256-GCM as `iv (12 bytes) || ciphertext || tag`; manifest key `HMAC-SHA256(storage_key,
//! "Manifest_" || version)`; item key `HKDF-SHA256(ikm = record_ikm, info = "20240801_SIGNAL_STORAGE_SERVICE_ITEM_"
//! || raw_id)`, or `HMAC-SHA256(storage_key, "Item_" || base64(raw_id))` without a record IKM. libsignal-service
//! decodes the plaintext into prost types, which drop fields they do not know; records written back must keep
//! them, so this module hands out the plaintext itself.

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit};
use anyhow::{anyhow, Result};
use base64::Engine;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::Rng;
use sha2::Sha256;

const IV_LEN: usize = 12;
const ITEM_KEY_INFO_PREFIX: &[u8] = b"20240801_SIGNAL_STORAGE_SERVICE_ITEM_";

/// The account's storage service key (derived from the master key).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct StorageKey(pub [u8; 32]);

impl std::fmt::Debug for StorageKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StorageKey(..)")
    }
}

fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(key).expect("HMAC accepts any key length");
    for p in parts {
        mac.update(p);
    }
    mac.finalize().into_bytes().into()
}

impl StorageKey {
    /// `HMAC-SHA256(master_key, "Storage Service Encryption")`.
    pub fn from_master_key(master_key: &[u8; 32]) -> Self {
        Self(hmac(master_key, &[b"Storage Service Encryption"]))
    }

    fn manifest_key(&self, version: u64) -> [u8; 32] {
        hmac(&self.0, &[b"Manifest_", version.to_string().as_bytes()])
    }

    fn item_key(&self, raw_id: &[u8], record_ikm: &[u8]) -> [u8; 32] {
        if record_ikm.is_empty() {
            let id = base64::engine::general_purpose::STANDARD.encode(raw_id);
            hmac(&self.0, &[b"Item_", id.as_bytes()])
        } else {
            let mut okm = [0u8; 32];
            Hkdf::<Sha256>::new(None, record_ikm)
                .expand_multi_info(&[ITEM_KEY_INFO_PREFIX, raw_id], &mut okm)
                .expect("32 bytes are a valid HKDF output length");
            okm
        }
    }

    pub fn decrypt_manifest(&self, version: u64, blob: &[u8]) -> Result<Vec<u8>> {
        decrypt(&self.manifest_key(version), blob)
    }

    pub fn encrypt_manifest(&self, version: u64, plain: &[u8]) -> Vec<u8> {
        encrypt(&self.manifest_key(version), plain)
    }

    pub fn decrypt_item(&self, raw_id: &[u8], record_ikm: &[u8], blob: &[u8]) -> Result<Vec<u8>> {
        decrypt(&self.item_key(raw_id, record_ikm), blob)
    }

    pub fn encrypt_item(&self, raw_id: &[u8], record_ikm: &[u8], plain: &[u8]) -> Vec<u8> {
        encrypt(&self.item_key(raw_id, record_ikm), plain)
    }
}

fn decrypt(key: &[u8; 32], blob: &[u8]) -> Result<Vec<u8>> {
    if blob.len() < IV_LEN {
        return Err(anyhow!("storage blob too short"));
    }
    let (iv, ct) = blob.split_at(IV_LEN);
    let iv: [u8; IV_LEN] = iv.try_into()?;
    Aes256Gcm::new(&(*key).into())
        .decrypt(&iv.into(), ct)
        .map_err(|_| anyhow!("storage blob does not decrypt"))
}

fn encrypt(key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    let iv: [u8; IV_LEN] = rand::rng().random();
    let ct = Aes256Gcm::new(&(*key).into()).encrypt(&iv.into(), plain).expect("AES-GCM encryption does not fail");
    let mut out = Vec::with_capacity(IV_LEN + ct.len());
    out.extend_from_slice(&iv);
    out.extend_from_slice(&ct);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use presage::libsignal_service::master_key::{MasterKey, StorageServiceKey};
    use presage::libsignal_service::prelude::ProtobufMessage;
    use presage::libsignal_service::proto::{ManifestRecord, StorageItem, StorageManifest, StorageRecord};
    use presage::libsignal_service::StorageService;

    /// Compatible with libsignal-service in both directions, with and without record IKM.
    #[test]
    fn same_scheme_as_libsignal_service() {
        let master = [9u8; 32];
        let ours = StorageKey::from_master_key(&master);
        let theirs = StorageServiceKey::from_master_key(&MasterKey { inner: master });
        assert_eq!(ours.0, theirs.inner);

        let manifest = ManifestRecord { version: 7, source_device: 2, identifiers: vec![], record_ikm: vec![4; 32] };
        let blob = ours.encrypt_manifest(7, &manifest.encode_to_vec());
        let decoded =
            StorageService::decrypt_manifest(&theirs, &StorageManifest { version: 7, value: blob }).unwrap();
        assert_eq!(decoded, manifest);
        let theirs_blob = StorageService::encrypt_manifest(&theirs, &manifest);
        assert_eq!(ours.decrypt_manifest(7, &theirs_blob.value).unwrap(), manifest.encode_to_vec());
        assert!(ours.decrypt_manifest(8, &theirs_blob.value).is_err());

        let record = StorageRecord::default();
        for ikm in [&[][..], &[4u8; 32][..]] {
            let id = vec![1u8; 16];
            let item = StorageService::encrypt_item(&theirs, id.clone(), &record, Some(ikm));
            assert_eq!(ours.decrypt_item(&id, ikm, &item.value).unwrap(), record.encode_to_vec());
            let blob = ours.encrypt_item(&id, ikm, &record.encode_to_vec());
            let back = StorageService::decrypt_item(&theirs, &StorageItem { key: id, value: blob }, Some(ikm)).unwrap();
            assert_eq!(back, record);
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
//! Thread identifiers as used in the interface: "c:<aci>", "c:PNI:<pni>" (someone found by phone number whose
//! ACI is not known yet), "g:<group-id-hex>", "n:self".

use anyhow::{anyhow, bail, Result};
use presage::libsignal_service::protocol::ServiceId;
use presage::libsignal_service::zkgroup::groups::{GroupMasterKey, GroupSecretParams};
use uuid::Uuid;

pub const SELF_THREAD: &str = "n:self";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadRef {
    /// A contact by ACI, or by PNI as long as the ACI is unknown.
    Contact(ServiceId),
    Group(String),
    SelfNote,
}

/// Thread of a contact; `id` is the contact's key: an ACI, or "PNI:<uuid>" (see `contact_key`).
pub fn contact_thread(id: &str) -> String {
    format!("c:{id}")
}

/// The key of a contact in the timeline (contacts, thread ids, authors): the ACI, or "PNI:<uuid>".
pub fn contact_key(sid: &ServiceId) -> String {
    sid.service_id_string()
}

thread_local! {
    /// Group identifiers by master key: the derivation is elliptic curve work, needed for every group message.
    static GROUP_IDS: std::cell::RefCell<std::collections::HashMap<[u8; 32], String>> = Default::default();
}

/// 32 byte group identifier (hex), derived from the master key.
pub fn group_id_hex(master_key: &[u8; 32]) -> String {
    if let Some(id) = GROUP_IDS.with(|c| c.borrow().get(master_key).cloned()) {
        return id;
    }
    let params = GroupSecretParams::derive_from_master_key(GroupMasterKey::new(*master_key));
    let id = hex::encode(params.get_group_identifier());
    GROUP_IDS.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= 1024 {
            c.clear();
        }
        c.insert(*master_key, id.clone());
    });
    id
}

pub fn group_thread(master_key: &[u8; 32]) -> String {
    format!("g:{}", group_id_hex(master_key))
}

pub fn parse_thread(id: &str) -> Result<ThreadRef> {
    if id == SELF_THREAD {
        return Ok(ThreadRef::SelfNote);
    }
    if let Some(key) = id.strip_prefix("c:") {
        return parse_contact(key).map(ThreadRef::Contact).ok_or_else(|| anyhow!("invalid thread id: {id}"));
    }
    if let Some(g) = id.strip_prefix("g:") {
        if g.len() == 64 && hex::decode(g).is_ok() {
            return Ok(ThreadRef::Group(g.to_owned()));
        }
    }
    bail!("invalid thread id: {id}")
}

/// A contact key (`contact_key`): an ACI or "PNI:<uuid>".
pub fn parse_contact(key: &str) -> Option<ServiceId> {
    ServiceId::parse_from_service_id_string(key)
}

/// An ACI given by the interface: a UUID, also as contact thread id ("c:<aci>").
pub fn parse_aci(s: &str) -> Result<Uuid> {
    Uuid::parse_str(s.strip_prefix("c:").unwrap_or(s)).map_err(|_| anyhow!("invalid aci: {s}"))
}

/// An ACI given as string or as 16 byte binary (protobuf fields come in both forms).
pub fn aci_of(s: Option<&str>, binary: Option<&[u8]>) -> Option<String> {
    if let Some(b) = binary {
        if let Ok(u) = Uuid::from_slice(b) {
            return Some(u.to_string());
        }
    }
    s.and_then(|s| Uuid::parse_str(s).ok()).map(|u| u.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        let u = Uuid::new_v4();
        assert_eq!(parse_thread(&contact_thread(&u.to_string())).unwrap(), ThreadRef::Contact(ServiceId::Aci(u.into())));
        let pni = ServiceId::Pni(u.into());
        assert_eq!(contact_key(&pni), format!("PNI:{u}"));
        assert_eq!(parse_thread(&contact_thread(&contact_key(&pni))).unwrap(), ThreadRef::Contact(pni));
        assert!(parse_thread("c:PNI:nope").is_err());
        assert_eq!(parse_thread("n:self").unwrap(), ThreadRef::SelfNote);
        let g = group_thread(&[3u8; 32]);
        assert!(matches!(parse_thread(&g).unwrap(), ThreadRef::Group(_)));
        assert!(parse_thread("x:1").is_err());
        assert_eq!(aci_of(None, Some(u.as_bytes())), Some(u.to_string()));
        assert_eq!(aci_of(Some(&u.to_string()), None), Some(u.to_string()));
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
//! Storage service records as Sigmo sees them: which chat a record belongs to and the chat state it carries
//! (muted, archived, blocked), and the same state written back into a record without touching anything else.

use anyhow::{bail, Result};
use presage::libsignal_service::prelude::ProtobufMessage;
use presage::libsignal_service::proto::{storage_record, ContactRecord, StorageRecord};

use super::wire;
use crate::ids;

/// Manifest identifier types (`ManifestRecord.Identifier.Type`) whose records Sigmo reads.
pub const CONTACT: i32 = 1;
pub const GROUP_V2: i32 = 3;
pub const ACCOUNT: i32 = 4;

pub fn is_tracked(kind: i32) -> bool {
    matches!(kind, CONTACT | GROUP_V2 | ACCOUNT)
}

/// `mutedUntilTimestamp` for "always": Android writes `Long.MAX_VALUE`, Desktop `Number.MAX_SAFE_INTEGER`.
const MUTED_FOREVER: u64 = i64::MAX as u64;
const MUTED_FOREVER_FROM: u64 = (1 << 53) - 1;

/// Sigmo's `muted_until` (0 = off, -1 = always, else ms) of a record value.
pub fn muted_from_storage(v: u64) -> i64 {
    match v {
        0 => 0,
        v if v >= MUTED_FOREVER_FROM => -1,
        v => v as i64,
    }
}

pub fn muted_to_storage(v: i64) -> u64 {
    match v {
        v if v < 0 => MUTED_FOREVER,
        v => v as u64,
    }
}

/// Whether two `muted_until` values mean the same at `now` (two mutes that ran out are both "off").
pub fn same_mute(a: i64, b: i64, now: i64) -> bool {
    let active = |m: i64| m == -1 || m > now;
    a == b || (!active(a) && !active(b))
}

/// Chat state shared through the storage service.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChatState {
    pub muted_until: i64,
    pub archived: bool,
    pub blocked: bool,
}

/// Fields of the chat state (`storage_pending.field`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    Muted,
    Archived,
    Blocked,
}

impl Field {
    pub const ALL: [Field; 3] = [Field::Muted, Field::Archived, Field::Blocked];

    pub fn name(self) -> &'static str {
        match self {
            Field::Muted => "muted",
            Field::Archived => "archived",
            Field::Blocked => "blocked",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.name() == s)
    }

    /// Field number in the record of `kind` (None: the record has no such field).
    fn number(self, kind: i32) -> Option<u32> {
        match (kind, self) {
            (CONTACT, Field::Blocked) => Some(9),
            (CONTACT, Field::Archived) => Some(11),
            (CONTACT, Field::Muted) => Some(13),
            (GROUP_V2, Field::Blocked) => Some(2),
            (GROUP_V2, Field::Archived) => Some(4),
            (GROUP_V2, Field::Muted) => Some(6),
            // The note to self: `noteToSelfArchived`.
            (ACCOUNT, Field::Archived) => Some(5),
            _ => None,
        }
    }
}

/// A decoded record: the chat it belongs to (None: none Sigmo has, e.g. a contact known only by phone number)
/// and its state.
#[derive(Debug, Clone)]
pub struct Parsed {
    pub thread: Option<String>,
    pub state: ChatState,
    /// Contact records also carry names, numbers and profile keys.
    pub contact: Option<ContactRecord>,
    /// Group records: the master key.
    pub group: Option<[u8; 32]>,
    /// The account record: muted chats stay archived when a message arrives (`keepMutedChatsArchived`).
    pub keep_muted_archived: Option<bool>,
}

/// Field number of the record of `kind` inside `StorageRecord` (the `oneof` field).
fn outer_number(kind: i32) -> Result<u32> {
    match kind {
        CONTACT => Ok(1),
        GROUP_V2 => Ok(3),
        ACCOUNT => Ok(4),
        other => bail!("record kind {other} is not handled"),
    }
}

/// Decodes a record (plaintext `StorageRecord`).
pub fn parse(plain: &[u8]) -> Result<Parsed> {
    let record = StorageRecord::decode(plain)?;
    Ok(match record.record {
        Some(storage_record::Record::Contact(c)) => {
            let thread = ids::aci_of(Some(&c.aci), Some(&c.aci_binary)).map(|a| ids::contact_thread(&a));
            let state = ChatState {
                muted_until: muted_from_storage(c.muted_until_timestamp),
                archived: c.archived,
                blocked: c.blocked,
            };
            Parsed { thread, state, contact: Some(c), group: None, keep_muted_archived: None }
        }
        Some(storage_record::Record::GroupV2(g)) => {
            let mk = <[u8; 32]>::try_from(g.master_key.as_slice()).ok();
            let state = ChatState {
                muted_until: muted_from_storage(g.muted_until_timestamp),
                archived: g.archived,
                blocked: g.blocked,
            };
            Parsed { thread: mk.as_ref().map(ids::group_thread), state, contact: None, group: mk, keep_muted_archived: None }
        }
        Some(storage_record::Record::Account(a)) => Parsed {
            thread: Some(ids::SELF_THREAD.to_owned()),
            state: ChatState { archived: a.note_to_self_archived, ..Default::default() },
            contact: None,
            group: None,
            keep_muted_archived: Some(a.keep_muted_chats_archived),
        },
        _ => Parsed { thread: None, state: ChatState::default(), contact: None, group: None, keep_muted_archived: None },
    })
}

/// Whether a mention of the user notifies in the chat of this record while it is muted: group records carry
/// `dontNotifyForMentionsIfMuted` (Signal's default: mentions notify); other records do not restrict it.
pub fn mentions_notify_when_muted(plain: &[u8]) -> bool {
    match StorageRecord::decode(plain).map(|r| r.record) {
        Ok(Some(storage_record::Record::GroupV2(g))) => !g.dont_notify_for_mentions_if_muted,
        _ => true,
    }
}

/// The record with `fields` set from `state`; every other byte stays as it was.
pub fn patch(kind: i32, plain: &[u8], fields: &[Field], state: &ChatState) -> Result<Vec<u8>> {
    let outer_n = outer_number(kind)?;
    let mut outer = wire::Message::parse(plain)?;
    let Some(inner) = outer.bytes_field(outer_n) else { bail!("record of kind {kind} without its content") };
    let mut inner = wire::Message::parse(inner)?;
    for f in fields {
        let Some(n) = f.number(kind) else { continue };
        match f {
            Field::Muted => inner.set_varint(n, muted_to_storage(state.muted_until)),
            Field::Archived => inner.set_bool(n, state.archived),
            Field::Blocked => inner.set_bool(n, state.blocked),
        }
    }
    outer.set_bytes(outer_n, &inner.encode());
    Ok(outer.encode())
}

/// Whether `fields` of a record of `kind` already hold `state`.
pub fn holds(kind: i32, record: &ChatState, fields: &[Field], state: &ChatState, now: i64) -> bool {
    fields.iter().filter(|f| f.number(kind).is_some()).all(|f| match f {
        Field::Muted => same_mute(record.muted_until, state.muted_until, now),
        Field::Archived => record.archived == state.archived,
        Field::Blocked => record.blocked == state.blocked,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use presage::libsignal_service::proto::{AccountRecord, GroupV2Record};

    fn encoded(record: storage_record::Record) -> Vec<u8> {
        StorageRecord { record: Some(record) }.encode_to_vec()
    }

    #[test]
    fn mute_values() {
        assert_eq!(muted_from_storage(0), 0);
        assert_eq!(muted_from_storage(i64::MAX as u64), -1);
        assert_eq!(muted_from_storage(9_007_199_254_740_991), -1);
        assert_eq!(muted_from_storage(1_800_000_000_000), 1_800_000_000_000);
        assert_eq!(muted_to_storage(-1), i64::MAX as u64);
        assert_eq!(muted_to_storage(0), 0);
        assert!(same_mute(5, 0, 10));
        assert!(!same_mute(20, 0, 10));
        assert!(same_mute(-1, -1, 10));
    }

    #[test]
    fn group_record_round_trip() {
        let mk = [3u8; 32];
        let plain = encoded(storage_record::Record::GroupV2(GroupV2Record {
            master_key: mk.to_vec(),
            muted_until_timestamp: i64::MAX as u64,
            hide_story: true,
            ..Default::default()
        }));
        let p = parse(&plain).unwrap();
        assert_eq!(p.thread.as_deref(), Some(ids::group_thread(&mk).as_str()));
        assert_eq!(p.state, ChatState { muted_until: -1, archived: false, blocked: false });

        let state = ChatState { muted_until: 0, archived: true, blocked: true };
        let out = patch(GROUP_V2, &plain, &[Field::Muted, Field::Archived], &state).unwrap();
        let p = parse(&out).unwrap();
        // Blocked was not among the fields.
        assert_eq!(p.state, ChatState { muted_until: 0, archived: true, blocked: false });
        let StorageRecord { record: Some(storage_record::Record::GroupV2(g)) } = StorageRecord::decode(out.as_slice()).unwrap() else {
            panic!("not a group record")
        };
        assert!(g.hide_story);
        assert!(holds(GROUP_V2, &p.state, &[Field::Archived], &state, 0));
        assert!(!holds(GROUP_V2, &p.state, &[Field::Blocked], &state, 0));
    }

    #[test]
    fn mentions_in_muted_groups() {
        let group = |dont| encoded(storage_record::Record::GroupV2(GroupV2Record { dont_notify_for_mentions_if_muted: dont, ..Default::default() }));
        assert!(mentions_notify_when_muted(&group(false)));
        assert!(!mentions_notify_when_muted(&group(true)));
        assert!(mentions_notify_when_muted(&encoded(storage_record::Record::Contact(ContactRecord::default()))));
        assert!(mentions_notify_when_muted(b"not a record"));
    }

    #[test]
    fn account_record_only_archives() {
        let plain = encoded(storage_record::Record::Account(AccountRecord { given_name: "A".into(), ..Default::default() }));
        let state = ChatState { muted_until: -1, archived: true, blocked: true };
        let out = patch(ACCOUNT, &plain, &Field::ALL, &state).unwrap();
        let p = parse(&out).unwrap();
        assert_eq!(p.thread.as_deref(), Some(ids::SELF_THREAD));
        assert_eq!(p.state, ChatState { muted_until: 0, archived: true, blocked: false });
        assert!(holds(ACCOUNT, &p.state, &Field::ALL, &state, 0));
    }
}

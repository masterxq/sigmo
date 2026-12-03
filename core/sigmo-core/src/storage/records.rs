// SPDX-License-Identifier: AGPL-3.0-or-later
//! Storage service records as Sigmo sees them: which chat a record belongs to and the chat state it carries
//! (muted, archived, blocked; calls in muted chats), and the same state written back into a record without touching
//! anything else.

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
    /// `notifyForCallsIfMuted` set to enabled (unset counts as disabled). Sigmo writes it only for the account
    /// record, where it is the account's setting for all chats.
    pub calls_when_muted: bool,
}

/// Fields of the chat state (`storage_pending.field`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    Muted,
    Archived,
    Blocked,
    CallsWhenMuted,
}

impl Field {
    pub const ALL: [Field; 4] = [Field::Muted, Field::Archived, Field::Blocked, Field::CallsWhenMuted];

    pub fn name(self) -> &'static str {
        match self {
            Field::Muted => "muted",
            Field::Archived => "archived",
            Field::Blocked => "blocked",
            Field::CallsWhenMuted => "calls_when_muted",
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
            // The account's `notifyForCallsIfMuted` (an `OptionalBool`, see `notify_for_calls_if_muted`).
            (ACCOUNT, Field::CallsWhenMuted) => Some(NOTIFY_FOR_CALLS_IF_MUTED_ACCOUNT),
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
    let calls_when_muted = |kind| notify_for_calls_if_muted(kind, plain) == Some(true);
    Ok(match record.record {
        Some(storage_record::Record::Contact(c)) => {
            let thread = ids::aci_of(Some(&c.aci), Some(&c.aci_binary)).map(|a| ids::contact_thread(&a));
            let state = ChatState {
                muted_until: muted_from_storage(c.muted_until_timestamp),
                archived: c.archived,
                blocked: c.blocked,
                calls_when_muted: calls_when_muted(CONTACT),
            };
            Parsed { thread, state, contact: Some(c), group: None, keep_muted_archived: None }
        }
        Some(storage_record::Record::GroupV2(g)) => {
            let mk = <[u8; 32]>::try_from(g.master_key.as_slice()).ok();
            let state = ChatState {
                muted_until: muted_from_storage(g.muted_until_timestamp),
                archived: g.archived,
                blocked: g.blocked,
                calls_when_muted: calls_when_muted(GROUP_V2),
            };
            Parsed { thread: mk.as_ref().map(ids::group_thread), state, contact: None, group: mk, keep_muted_archived: None }
        }
        Some(storage_record::Record::Account(a)) => Parsed {
            thread: Some(ids::SELF_THREAD.to_owned()),
            state: ChatState { archived: a.note_to_self_archived, calls_when_muted: calls_when_muted(ACCOUNT), ..Default::default() },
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

/// Field number of `notifyForCallsIfMuted` in the account record.
const NOTIFY_FOR_CALLS_IF_MUTED_ACCOUNT: u32 = 56;

/// `notifyForCallsIfMuted` of a record (an `OptionalBool`, not in the protobuf files of this build): of a contact
/// or group record whether calls ring in the muted chat (None: unset, the account's setting counts), of the
/// account record that setting.
pub fn notify_for_calls_if_muted(kind: i32, plain: &[u8]) -> Option<bool> {
    let number = match kind {
        CONTACT => 28,
        GROUP_V2 => 14,
        ACCOUNT => NOTIFY_FOR_CALLS_IF_MUTED_ACCOUNT,
        _ => return None,
    };
    let outer = wire::Message::parse(plain).ok()?;
    let inner = wire::Message::parse(outer.bytes_field(outer_number(kind).ok()?)?).ok()?;
    match inner.varint_field(number)? {
        1 => Some(true),
        2 => Some(false),
        _ => None,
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
            // OptionalBool: 1 enabled, 2 disabled
            Field::CallsWhenMuted => inner.set_varint(n, if state.calls_when_muted { 1 } else { 2 }),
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
        Field::CallsWhenMuted => record.calls_when_muted == state.calls_when_muted,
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
        assert_eq!(p.state, ChatState { muted_until: -1, archived: false, blocked: false, ..Default::default() });

        let state = ChatState { muted_until: 0, archived: true, blocked: true, ..Default::default() };
        let out = patch(GROUP_V2, &plain, &[Field::Muted, Field::Archived], &state).unwrap();
        let p = parse(&out).unwrap();
        // Blocked was not among the fields.
        assert_eq!(p.state, ChatState { muted_until: 0, archived: true, blocked: false, ..Default::default() });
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
    fn calls_in_muted_chats() {
        let mut contact = wire::Message::parse(&encoded(storage_record::Record::Contact(ContactRecord::default()))).unwrap();
        assert_eq!(notify_for_calls_if_muted(CONTACT, &contact.encode()), None);
        for (value, expected) in [(1, Some(true)), (2, Some(false)), (0, None)] {
            let mut inner = wire::Message::default();
            inner.set_varint(28, value);
            contact.set_bytes(1, &inner.encode());
            assert_eq!(notify_for_calls_if_muted(CONTACT, &contact.encode()), expected);
        }
        let mut account = wire::Message::default();
        let mut inner = wire::Message::parse(&AccountRecord { given_name: "A".into(), ..Default::default() }.encode_to_vec()).unwrap();
        inner.set_varint(56, 1);
        account.set_bytes(4, &inner.encode());
        assert_eq!(notify_for_calls_if_muted(ACCOUNT, &account.encode()), Some(true));
        assert_eq!(notify_for_calls_if_muted(ACCOUNT, b"not a record"), None);
    }

    #[test]
    fn account_record_archives_and_lets_calls_through() {
        let plain = encoded(storage_record::Record::Account(AccountRecord { given_name: "A".into(), ..Default::default() }));
        let state = ChatState { muted_until: -1, archived: true, blocked: true, calls_when_muted: true };
        let out = patch(ACCOUNT, &plain, &Field::ALL, &state).unwrap();
        let p = parse(&out).unwrap();
        assert_eq!(p.thread.as_deref(), Some(ids::SELF_THREAD));
        assert_eq!(p.state, ChatState { muted_until: 0, archived: true, blocked: false, calls_when_muted: true });
        assert_eq!(notify_for_calls_if_muted(ACCOUNT, &out), Some(true));
        assert!(holds(ACCOUNT, &p.state, &Field::ALL, &state, 0));
        let off = ChatState { calls_when_muted: false, ..state };
        assert!(!holds(ACCOUNT, &p.state, &[Field::CallsWhenMuted], &off, 0));
        let out = patch(ACCOUNT, &out, &[Field::CallsWhenMuted], &off).unwrap();
        assert_eq!(notify_for_calls_if_muted(ACCOUNT, &out), Some(false));
    }
}

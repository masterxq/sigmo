// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sample people, groups and history of the demo account. The history reaches the timeline the way a real
//! account's does: as contact sync, storage service records and incoming or synced messages, handed to the
//! receive processing of the core.

use std::rc::Rc;

use anyhow::Result;
use presage::libsignal_service::content::ContentBody;
use presage::libsignal_service::groups_v2::{self as gv2, AccessControl, AccessRequired, Member, PendingMember, Role, Timer};
use presage::libsignal_service::proto::{
    body_range, data_message, receipt_message, story_message, sync_message, text_attachment, AccountRecord, BodyRange,
    ContactRecord, GroupV2Record, StoryDistributionListRecord,
    DataMessage, EditMessage, GroupContextV2, ReceiptMessage, StoryMessage, SyncMessage, TextAttachment,
};
use presage::libsignal_service::protocol::{Aci, IdentityKeyPair, IdentityKeyStore, Pni, ProtocolAddress, ServiceId};
use presage::libsignal_service::zkgroup::profiles::ProfileKey;
use presage::model::contacts::Contact;
use presage::model::messages::Received;
use presage::store::{ContentsStore, StateStore, Sticker, StickerPack, StickerPackManifest, Store};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde_json::json;
use uuid::Uuid;

use super::media::{self, Avatar, Photo};
use super::Server;
use crate::core::Core;
use crate::net::Device;
use crate::timeline::now_ms;

/// 32 bytes derived from `n`: the same on every run.
pub fn seed_bytes(n: u64) -> [u8; 32] {
    StdRng::seed_from_u64(0x5167_6d6f_0000_0000 ^ n).random()
}

fn uuid(n: u64) -> Uuid {
    let b = seed_bytes(n);
    uuid::Builder::from_random_bytes(b[..16].try_into().expect("16 bytes")).into_uuid()
}

fn aci(n: u64) -> Aci {
    Aci::from(uuid(n))
}

/// A person of the demo world.
pub struct Person {
    pub key: &'static str,
    pub aci: Aci,
    /// Phone number identity; contact discovery answers with it alone for people whose profile key the account
    /// does not know (the ACI needs the access key).
    pub pni: Pni,
    pub given: &'static str,
    pub family: &'static str,
    pub number: &'static str,
    pub username: &'static str,
    pub about: &'static str,
    pub avatar: Option<Vec<u8>>,
    pub profile_key: ProfileKey,
    /// Has a profile (name, picture) that the profile key opens.
    pub has_profile: bool,
    /// Is in the address book of the primary device (contact sync, storage service).
    pub in_address_book: bool,
    /// Has a Signal account that accepts messages.
    pub reachable: bool,
    /// Index for the identity key.
    seed: u64,
}

pub struct People {
    pub me: Aci,
    pub profile_key: ProfileKey,
    pub avatar: Vec<u8>,
    pub people: Vec<Person>,
}

pub fn people() -> People {
    type Look = Option<(Avatar, [u8; 3], [u8; 3], u64)>;
    #[rustfmt::skip]
    let list: [(&str, &str, &str, &str, &str, &str, Look); 17] = [
        ("mia", "Mia", "Hoffmann", "+4915100000101", "", "Kaffee zuerst ☕", Some((Avatar::Portrait, [0xf2, 0xa6, 0x8a], [0xc0, 0x5a, 0x6a], 3))),
        ("jonas", "Jonas", "Weber", "+4915100000102", "", "", Some((Avatar::Portrait, [0x7f, 0xb7, 0xd9], [0x2f, 0x5f, 0x7f], 8))),
        ("lena", "Lena", "Fischer", "+4915100000103", "", "Immer draußen", Some((Avatar::Bokeh, [0x9b, 0x6b, 0xd6], [0xe0, 0x7b, 0x9a], 21))),
        ("ben", "Ben", "Schulz", "+4915100000104", "", "", None),
        ("clara", "Clara", "Wagner", "+4915100000105", "", "Fotografie und Berge", Some((Avatar::Portrait, [0xa8, 0xd5, 0x9a], [0x3d, 0x7a, 0x55], 5))),
        ("david", "David", "Becker", "+4915100000106", "", "", None),
        ("emma", "Emma", "Klein", "+4915100000107", "", "", Some((Avatar::Leaf, [0x5f, 0xb3, 0x8a], [0x1f, 0x6a, 0x4a], 2))),
        ("finn", "Finn", "Wolf", "", "finn.42", "Repair-Café jeden Samstag", None),
        ("mama", "Sabine", "Berger", "+4915100000109", "", "", Some((Avatar::Portrait, [0xf5, 0xd0, 0x8a], [0xd0, 0x80, 0x40], 13))),
        ("papa", "Thomas", "Berger", "+4915100000110", "", "", None),
        ("hanna", "Hanna", "Berger", "+4915100000111", "", "", Some((Avatar::Sun, [0xff, 0xb3, 0x47], [0xe8, 0x5d, 0x3f], 4))),
        ("paul", "Paul", "Neumann", "+4915100000112", "", "", None),
        ("tobias", "Tobias", "Lang", "+4915100000113", "", "", None),
        ("kai", "", "", "+4915100000114", "", "", None),
        ("ghost", "", "", "", "", "", None),
        ("paula", "Paula", "Richter", "+4915100000116", "", "Neu hier", Some((Avatar::Bokeh, [0xf0, 0xb8, 0x6e], [0x6b, 0x8e, 0xd6], 51))),
        ("robert", "Robert", "Kühn", "+4915100000117", "", "", None),
    ];
    let people = list
        .into_iter()
        .zip(1u64..)
        .map(|((key, given, family, number, username, about, look), n)| Person {
            key,
            aci: aci(n),
            pni: Pni::from(uuid(600 + n)),
            given,
            family,
            number,
            username,
            about,
            avatar: look.map(|(kind, a, b, seed)| media::avatar(kind, a, b, seed)),
            profile_key: ProfileKey::create(seed_bytes(100 + n)),
            has_profile: !given.is_empty() && key != "robert",
            in_address_book: !number.is_empty() && key != "paula",
            reachable: key != "robert",
            seed: 200 + n,
        })
        .collect();
    People {
        me: aci(0),
        profile_key: ProfileKey::create(seed_bytes(100)),
        avatar: media::avatar(Avatar::Portrait, [0x5b, 0x8d, 0xd6], [0x2a, 0x4a, 0x8a], 11),
        people,
    }
}

const DAY: u64 = 24 * 3600 * 1000;

/// A time `days` days ago at `h:m` (UTC day boundaries).
fn at(days: u64, h: u64, m: u64) -> u64 {
    let now = now_ms() as u64;
    now - now % DAY - days * DAY + (h * 60 + m) * 60_000
}

fn ago(minutes: u64) -> u64 {
    now_ms() as u64 - minutes * 60_000
}

pub fn devices() -> Vec<Device> {
    vec![
        Device { id: 1, name: "Pixel 7".into(), created: at(400, 10, 0) as i64, last_seen: ago(30) as i64 },
        Device { id: 2, name: "Laptop".into(), created: at(120, 18, 0) as i64, last_seen: at(2, 22, 0) as i64 },
        Device { id: super::THIS_DEVICE, name: "Sigmo".into(), created: at(10, 12, 0) as i64, last_seen: now_ms() },
    ]
}

/// The contact sync of the primary device: names from its address book, numbers.
pub fn contact_sync(people: &[Person]) -> Vec<Contact> {
    people
        .iter()
        .filter(|p| p.in_address_book)
        .map(|p| Contact {
            uuid: p.aci.into(),
            phone_number: p.number.parse().ok(),
            name: format!("{} {}", p.given, p.family).trim().to_owned(),
            verified: Default::default(),
            profile_key: Vec::new(),
            expire_timer: 0,
            expire_timer_version: 1,
            inbox_position: 0,
            avatar: None,
        })
        .collect()
}

/// What the primary device keeps in the storage service, as (kind, plaintext record): contact records (address
/// book names, numbers, profile keys; Tobias blocked), the groups of the account (family muted), the account record
/// and a story list Sigmo does not read (the phone archives two chats later, see `fill`). A contact
/// record and the account record carry a field of a newer client, which writes have to keep.
pub(crate) fn storage_seed(server: &Server) -> Vec<(i32, Vec<u8>)> {
    use crate::storage::{records, wire};
    use presage::libsignal_service::prelude::ProtobufMessage;
    // Field 111 = 1, unknown to this program.
    const FUTURE_FIELD: [u8; 3] = [0xf8, 0x06, 0x01];
    let record = |kind: u32, mut inner: Vec<u8>, future: bool| {
        if future {
            inner.extend(FUTURE_FIELD);
        }
        let mut outer = wire::Message::default();
        outer.push_bytes(kind, &inner);
        outer.encode()
    };
    let mut out = Vec::new();
    for p in server.people.iter().filter(|p| p.in_address_book) {
        let contact = ContactRecord {
            aci: p.aci.service_id_string(),
            aci_binary: Uuid::from(p.aci).as_bytes().to_vec(),
            e164: p.number.into(),
            profile_key: if p.has_profile { p.profile_key.get_bytes().to_vec() } else { Vec::new() },
            given_name: p.given.into(),
            family_name: p.family.into(),
            system_given_name: p.given.into(),
            system_family_name: p.family.into(),
            blocked: p.key == "tobias",
            ..Default::default()
        };
        out.push((records::CONTACT, record(1, contact.encode_to_vec(), p.key == "mia")));
    }
    for spec in GROUPS.iter().filter(|g| g.members.iter().any(|m| m.trim_start_matches('!') == "me")) {
        let group = GroupV2Record {
            master_key: master_key(spec).to_vec(),
            muted_until_timestamp: if spec.key == "family" { i64::MAX as u64 } else { 0 },
            ..Default::default()
        };
        out.push((records::GROUP_V2, record(3, group.encode_to_vec(), false)));
    }
    let account = AccountRecord {
        profile_key: server.profile_key.get_bytes().to_vec(),
        given_name: "Alex".into(),
        family_name: "Berger".into(),
        read_receipts: true,
        typing_indicators: true,
        ..Default::default()
    };
    out.push((records::ACCOUNT, record(4, account.encode_to_vec(), true)));
    let story = StoryDistributionListRecord { identifier: seed_bytes(952)[..16].to_vec(), name: "Meine Story".into(), ..Default::default() };
    out.push((5, record(5, story.encode_to_vec(), false)));
    out
}

pub fn blocked_sync(people: &[Person]) -> SyncMessage {
    let blocked: Vec<&Person> = people.iter().filter(|p| p.key == "tobias").collect();
    SyncMessage {
        content: Some(sync_message::Content::Blocked(sync_message::Blocked {
            numbers: blocked.iter().map(|p| p.number.to_owned()).collect(),
            acis: blocked.iter().map(|p| p.aci.service_id_string()).collect(),
            acis_binary: blocked.iter().map(|p| Uuid::from(p.aci).as_bytes().to_vec()).collect(),
            group_ids: Vec::new(),
        })),
        ..Default::default()
    }
}

pub fn config_sync() -> SyncMessage {
    SyncMessage {
        content: Some(sync_message::Content::Configuration(sync_message::Configuration {
            read_receipts: Some(true),
            unidentified_delivery_indicators: Some(false),
            typing_indicators: Some(true),
            link_previews: Some(false),
        })),
        ..Default::default()
    }
}

// ------------------------------------------------------------------------------------------------- groups

struct GroupSpec {
    key: &'static str,
    title: &'static str,
    description: &'static str,
    avatar: Option<(Avatar, [u8; 3], [u8; 3], u64)>,
    /// Members with "!" in front are admins; "me" is the demo account.
    members: &'static [&'static str],
    pending: &'static [&'static str],
    link: Link,
}

/// Invite link of a sample group.
#[derive(Clone, Copy, PartialEq)]
enum Link {
    Off,
    /// Anyone with the link joins.
    Open,
    /// An admin approves who asks to join.
    Approval,
}

/// The first groups have the demo account as member; the last two only come up as invite links in chats.
const GROUPS: [GroupSpec; 6] = [
    GroupSpec {
        key: "hike",
        title: "Wandergruppe Harz",
        description: "Monatliche Touren im Harz. Treffpunkt meistens Bahnhof Bad Harzburg.",
        avatar: Some((Avatar::Mountains, [0x8f, 0xc3, 0xe8], [0xf2, 0xc1, 0x8d], 31)),
        members: &["!me", "!lena", "ben", "jonas", "clara"],
        pending: &["paul"],
        link: Link::Open,
    },
    GroupSpec {
        key: "family",
        title: "Familie",
        description: "",
        avatar: Some((Avatar::Sun, [0xff, 0xc8, 0x6b], [0xe0, 0x6b, 0x4d], 9)),
        members: &["me", "!mama", "papa", "hanna"],
        pending: &[],
        link: Link::Off,
    },
    GroupSpec {
        key: "solar",
        title: "Balkonkraftwerk Sammelbestellung",
        description: "Sammelbestellung für die Nachbarschaft. Lieferung voraussichtlich Ende des Monats.",
        avatar: None,
        members: &["!me", "david", "emma", "paul", "ghost"],
        pending: &[],
        link: Link::Open,
    },
    GroupSpec {
        key: "move",
        title: "Umzug Oktober",
        description: "",
        avatar: Some((Avatar::Bokeh, [0x6b, 0x8e, 0xd6], [0x45, 0xb0, 0xa0], 41)),
        members: &["me", "!david", "ben"],
        pending: &[],
        link: Link::Off,
    },
    GroupSpec {
        key: "run",
        title: "Lauftreff Nord",
        description: "Dienstags und donnerstags um 18 Uhr am Stadtparkeingang, alle Tempos willkommen.",
        avatar: Some((Avatar::Leaf, [0x9c, 0xd6, 0x8a], [0x3f, 0x8f, 0x6a], 52)),
        members: &["!emma", "jonas", "tobias"],
        pending: &[],
        link: Link::Open,
    },
    GroupSpec {
        key: "repair",
        title: "Repair-Café Helfer",
        description: "Absprachen für die Samstage im Repair-Café.",
        avatar: None,
        members: &["!finn", "clara"],
        pending: &[],
        link: Link::Approval,
    },
];

/// The group call running at start (demo SFU): in the family group, era "demo" as the call update of the sample
/// history, started by Thomas, with Sabine, whose camera is on.
pub(crate) fn running_group_call() -> ([u8; 32], &'static str, [(&'static str, bool); 2]) {
    (master_key(group_spec("family")), "demo", [("papa", false), ("mama", true)])
}

fn master_key(spec: &GroupSpec) -> [u8; 32] {
    let n = GROUPS.iter().position(|g| g.key == spec.key).unwrap_or(0) as u64;
    seed_bytes(300 + n)
}

fn link_password(spec: &GroupSpec) -> Vec<u8> {
    let n = GROUPS.iter().position(|g| g.key == spec.key).unwrap_or(0) as u64;
    seed_bytes(400 + n)[..16].to_vec()
}

/// The invite link of a sample group.
pub(crate) fn invite_link(key: &str) -> String {
    let spec = group_spec(key);
    gv2::GroupInviteLink { master_key: master_key(spec), password: link_password(spec) }.to_url()
}

/// Puts the sample groups on the demo group server.
fn add_groups(server: &Server) {
    for spec in &GROUPS {
        let member = |name: &str| {
            let (admin, name) = name.strip_prefix('!').map_or((false, name), |n| (true, n));
            let (aci, profile_key) = if name == "me" {
                (server.me, server.profile_key)
            } else {
                let p = server.person_by_key(name);
                (p.aci, p.profile_key)
            };
            Member {
                aci,
                role: if admin { Role::Administrator } else { Role::Default },
                profile_key,
                joined_at_version: 0,
                label: None,
                label_emoji: None,
            }
        };
        let avatar = spec.avatar.map(|(kind, a, b, seed)| media::avatar(kind, a, b, seed));
        let group = gv2::Group {
            title: spec.title.into(),
            avatar: avatar.map(|a| server.put(format!("groups/{}", spec.key), a)).unwrap_or_default(),
            disappearing_messages_timer: None::<Timer>,
            access_control: Some(AccessControl {
                attributes: AccessRequired::Member,
                members: AccessRequired::Member,
                add_from_invite_link: match spec.link {
                    Link::Off => AccessRequired::Unsatisfiable,
                    Link::Open => AccessRequired::Any,
                    Link::Approval => AccessRequired::Administrator,
                },
                member_label: AccessRequired::Member,
            }),
            version: 1,
            members: spec.members.iter().map(|m| member(m)).collect(),
            members_pending_profile_key: spec
                .pending
                .iter()
                .map(|p| PendingMember {
                    address: ServiceId::Aci(server.person_by_key(p).aci),
                    role: Role::Default,
                    added_by_aci: server.me,
                    timestamp: at(5, 12, 0),
                })
                .collect(),
            members_pending_admin_approval: Vec::new(),
            invite_link_password: if spec.link == Link::Off { Vec::new() } else { link_password(spec) },
            description_text: Some(spec.description.to_owned()).filter(|d| !d.is_empty()),
            announcements_only: false,
            members_banned: Vec::new(),
            terminated: false,
        };
        server.add_group(master_key(spec), group);
    }
}

/// After a restart of a filled demo directory: the server knows its groups again (changes made before the
/// restart are lost on the server side).
pub fn restore_server(server: &Server) {
    add_groups(server);
    server.seed_storage(storage_seed(server));
}

/// Threads in which the simulation writes.
pub fn simulation_threads(server: &Server) -> Vec<String> {
    let mut threads: Vec<String> =
        ["mia", "jonas", "emma"].iter().map(|k| crate::ids::contact_thread(&server.person_by_key(k).aci.service_id_string())).collect();
    threads.push(crate::ids::group_thread(&master_key(&GROUPS[0])));
    threads
}

// ------------------------------------------------------------------------------------------------- history

#[derive(Clone, Copy)]
enum Chat {
    With(&'static str),
    Group(&'static str),
    Notes,
}

/// A message: (author, sent timestamp).
type Ref = (Aci, u64);

/// Builds the history as the contents a linked device would receive.
struct Script<'a> {
    s: &'a Server,
    items: Vec<Received>,
    /// Incoming messages per thread, in order, for the read state.
    incoming: Vec<(String, Ref)>,
}

impl<'a> Script<'a> {
    fn aci_of(&self, who: &str) -> Aci {
        if who == "me" { self.s.me } else { self.s.person_by_key(who).aci }
    }

    fn thread(&self, chat: Chat) -> String {
        match chat {
            Chat::With(k) => crate::ids::contact_thread(&self.aci_of(k).service_id_string()),
            Chat::Group(g) => crate::ids::group_thread(&master_key(group_spec(g))),
            Chat::Notes => crate::ids::SELF_THREAD.to_owned(),
        }
    }

    fn base(&self, chat: Chat, ts: u64) -> DataMessage {
        let group_v2 = match chat {
            Chat::Group(g) => Some(GroupContextV2 { master_key: Some(master_key(group_spec(g)).to_vec()), revision: Some(1), group_change: None }),
            _ => None,
        };
        DataMessage { timestamp: Some(ts), group_v2, ..Default::default() }
    }

    /// Sends `dm` from `who` ("me" = from the primary device, as a sync transcript).
    fn post(&mut self, who: &str, chat: Chat, mut dm: DataMessage) -> Ref {
        let ts = dm.timestamp.unwrap_or_default();
        if who == "me" {
            let destination = match chat {
                Chat::With(k) => Some(self.aci_of(k).service_id_string()),
                Chat::Notes => Some(self.s.me.service_id_string()),
                Chat::Group(_) => None,
            };
            let sent = sync_message::Sent { destination_service_id: destination, timestamp: Some(ts), message: Some(dm), ..Default::default() };
            let body = SyncMessage { content: Some(sync_message::Content::Sent(sent)), ..Default::default() };
            self.push(self.s.me, ts, body.into());
            return (self.s.me, ts);
        }
        let p = self.s.person_by_key(who);
        if p.has_profile {
            dm.profile_key = Some(p.profile_key.get_bytes().to_vec());
        }
        let visible = dm.body.is_some()
            || !dm.attachments.is_empty()
            || dm.sticker.is_some()
            || dm.poll_create.is_some()
            || !dm.contact.is_empty();
        let aci = p.aci;
        self.push(aci, ts, dm.into());
        if visible {
            self.incoming.push((self.thread(chat), (aci, ts)));
        }
        (aci, ts)
    }

    fn push(&mut self, from: Aci, ts: u64, body: ContentBody) {
        self.items.push(Received::Content(Box::new(self.s.content(from, 1, ts, body))));
    }

    fn text(&mut self, who: &str, chat: Chat, ts: u64, body: &str) -> Ref {
        let mut dm = self.base(chat, ts);
        dm.body = Some(body.into());
        self.post(who, chat, dm)
    }

    fn with(&mut self, who: &str, chat: Chat, ts: u64, body: &str, f: impl FnOnce(&mut DataMessage)) -> Ref {
        let mut dm = self.base(chat, ts);
        dm.body = Some(body.to_owned()).filter(|b| !b.is_empty());
        f(&mut dm);
        self.post(who, chat, dm)
    }

    fn react(&mut self, who: &str, chat: Chat, target: Ref, emoji: &str) {
        let mut dm = self.base(chat, target.1 + 60_000);
        dm.reaction = Some(data_message::Reaction {
            emoji: Some(emoji.into()),
            remove: Some(false),
            target_author_aci: Some(target.0.service_id_string()),
            target_author_aci_binary: Some(Uuid::from(target.0).as_bytes().to_vec()),
            target_sent_timestamp: Some(target.1),
        });
        self.post(who, chat, dm);
    }

    fn quote(target: Ref, text: &str) -> data_message::Quote {
        data_message::Quote {
            id: Some(target.1),
            author_aci: Some(target.0.service_id_string()),
            author_aci_binary: Some(Uuid::from(target.0).as_bytes().to_vec()),
            text: Some(text.into()),
            r#type: Some(data_message::quote::Type::Normal.into()),
            ..Default::default()
        }
    }

    /// A mention of `who` at `start` (on a U+FFFC of the body).
    fn mention(&self, who: &str, start: u32) -> BodyRange {
        BodyRange {
            start: Some(start),
            length: Some(1),
            associated_value: Some(body_range::AssociatedValue::MentionAci(self.aci_of(who).service_id_string())),
        }
    }

    fn style(start: u32, length: u32, style: body_range::Style) -> BodyRange {
        BodyRange { start: Some(start), length: Some(length), associated_value: Some(body_range::AssociatedValue::Style(style.into())) }
    }

    fn poll(&mut self, who: &str, chat: Chat, ts: u64, question: &str, options: &[&str], multiple: bool) -> Ref {
        self.with(who, chat, ts, "", |dm| {
            dm.poll_create = Some(data_message::PollCreate {
                question: Some(question.into()),
                allow_multiple: Some(multiple),
                options: options.iter().map(|o| (*o).to_owned()).collect(),
            });
            dm.required_protocol_version = Some(8);
        })
    }

    fn vote(&mut self, who: &str, chat: Chat, poll: Ref, options: &[u32]) {
        let mut dm = self.base(chat, poll.1 + 120_000 + u64::from(options.first().copied().unwrap_or(0)));
        dm.poll_vote = Some(data_message::PollVote {
            target_author_aci_binary: Some(Uuid::from(poll.0).as_bytes().to_vec()),
            target_sent_timestamp: Some(poll.1),
            option_indexes: options.to_vec(),
            vote_count: Some(1),
        });
        self.post(who, chat, dm);
    }

    /// `who` ends their poll.
    fn end_poll(&mut self, who: &str, chat: Chat, poll: Ref, ts: u64) {
        let mut dm = self.base(chat, ts);
        dm.poll_terminate = Some(data_message::PollTerminate { target_sent_timestamp: Some(poll.1) });
        self.post(who, chat, dm);
    }

    /// A text story of `who` to their contacts.
    fn story(&mut self, who: &str, ts: u64, text: &str, background: u32) {
        let story = StoryMessage {
            attachment: Some(story_message::Attachment::TextAttachment(TextAttachment {
                text: Some(text.into()),
                text_foreground_color: Some(0xffff_ffff),
                background: Some(text_attachment::Background::Color(background)),
                ..Default::default()
            })),
            allows_replies: Some(true),
            ..Default::default()
        };
        let aci = self.aci_of(who);
        self.push(aci, ts, ContentBody::StoryMessage(story));
    }

    /// A sticker of a demo pack, as a sender attaches it.
    fn sticker(&self, pack: u64, id: u32) -> data_message::Sticker {
        let spec = PACKS.iter().find(|p| p.0 == pack).expect("demo pack");
        let (color, emoji) = spec.4[id as usize - 1];
        let data = self.s.attachment(media::sticker(color), "image/png", None, (512, 512), 0);
        data_message::Sticker {
            pack_id: Some(pack_id(spec.0)),
            pack_key: Some(seed_bytes(spec.1).to_vec()),
            sticker_id: Some(id),
            data: Some(data),
            emoji: Some(emoji.into()),
        }
    }

    /// Receipts of `who` for our messages.
    fn receipt(&mut self, who: &str, read: bool, messages: &[Ref]) {
        let kind = if read { receipt_message::Type::Read } else { receipt_message::Type::Delivery };
        let rm = ReceiptMessage { r#type: Some(kind.into()), timestamp: messages.iter().map(|m| m.1).collect() };
        let ts = messages.iter().map(|m| m.1).max().unwrap_or_default() + 30_000;
        let aci = self.aci_of(who);
        self.push(aci, ts, rm.into());
    }

    fn group_update(&mut self, who: &str, group: &'static str, ts: u64) {
        let mut dm = self.base(Chat::Group(group), ts);
        if let Some(g) = dm.group_v2.as_mut() {
            g.group_change = Some(Vec::new());
        }
        self.post(who, Chat::Group(group), dm);
    }

    fn photo(&self, kind: Photo, w: u32, h: u32, seed: u64, caption: &str) -> presage::libsignal_service::proto::AttachmentPointer {
        let mut p = self.s.attachment(media::photo(kind, w, h, seed), "image/jpeg", None, (w, h), 0);
        p.caption = Some(caption.to_owned()).filter(|c| !c.is_empty());
        p
    }

    fn voice(&self, ms: u32, seed: u64) -> presage::libsignal_service::proto::AttachmentPointer {
        self.s.attachment(media::voice(ms, seed), "audio/wav", None, (0, 0), crate::receive::FLAG_VOICE_MESSAGE)
    }

    /// Read sync from the primary device: everything incoming is read, except the newest `unread` messages of
    /// the listed threads.
    fn read_state(&mut self, unread: &[(Chat, usize)]) {
        let mut read = Vec::new();
        for (thread, list) in group_by_thread(&self.incoming) {
            let keep = unread.iter().find(|(c, _)| self.thread(*c) == thread).map_or(0, |(_, n)| *n);
            for (aci, ts) in &list[..list.len().saturating_sub(keep)] {
                read.push(sync_message::Read {
                    sender_aci: Some(aci.service_id_string()),
                    sender_aci_binary: Some(Uuid::from(*aci).as_bytes().to_vec()),
                    timestamp: Some(*ts),
                });
            }
        }
        let body = SyncMessage { read, ..Default::default() };
        let me = self.s.me;
        self.push(me, now_ms() as u64, body.into());
    }
}

fn group_spec(key: &str) -> &'static GroupSpec {
    GROUPS.iter().find(|g| g.key == key).unwrap_or(&GROUPS[0])
}

fn group_by_thread(list: &[(String, Ref)]) -> Vec<(String, Vec<Ref>)> {
    let mut out: Vec<(String, Vec<Ref>)> = Vec::new();
    for (t, r) in list {
        match out.iter_mut().find(|(x, _)| x == t) {
            Some((_, v)) => v.push(*r),
            None => out.push((t.clone(), vec![*r])),
        }
    }
    for (_, v) in &mut out {
        v.sort_by_key(|r| r.1);
    }
    out
}

/// A minimal one-page PDF.
fn pdf(title: &str) -> Vec<u8> {
    format!(
        "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
         3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>endobj\n\
         4 0 obj<</Length 44>>stream\nBT /F1 18 Tf 72 760 Td ({title}) Tj ET\nendstream endobj\n\
         5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n"
    )
    .into_bytes()
}

/// Sticker packs of the demo: id seed, key seed, title, author, stickers (color, emoji). The first is installed
/// on the primary device (so here after linking); the second comes with a sticker in the hiking group.
type PackSpec = (u64, u64, &'static str, &'static str, &'static [([u8; 3], &'static str)]);
const PACKS: [PackSpec; 2] = [
    (500, 501, "Sigmo Smileys", "Sigmo", &[
        ([0xff, 0xc8, 0x3d], "😊"), ([0x6f, 0xc3, 0xff], "😎"), ([0xff, 0x8a, 0x80], "😍"), ([0x9c, 0xe0, 0x8a], "🤗"),
    ]),
    (510, 511, "Unterwegs", "Sigmo", &[([0x8d, 0x6e, 0x63], "🥾"), ([0x4d, 0xb6, 0xac], "⛰️"), ([0xff, 0xb7, 0x4d], "☀️")]),
];

fn pack_id(seed: u64) -> Vec<u8> {
    seed_bytes(seed)[..16].to_vec()
}

/// A demo sticker pack with its pictures, as presage stores an installed pack.
pub(crate) fn sticker_pack(id: &[u8]) -> Option<StickerPack> {
    let (id_seed, key_seed, title, author, stickers) = PACKS.iter().find(|p| pack_id(p.0) == id)?;
    let stickers = stickers
        .iter()
        .enumerate()
        .map(|(i, (color, emoji))| Sticker {
            id: i as u32 + 1,
            emoji: Some((*emoji).to_owned()),
            content_type: Some("image/png".into()),
            bytes: Some(media::sticker(*color)),
        })
        .collect();
    Some(StickerPack {
        id: pack_id(*id_seed),
        key: seed_bytes(*key_seed).to_vec(),
        manifest: StickerPackManifest { title: (*title).into(), author: (*author).into(), cover: None, stickers },
    })
}

fn history(s: &Server) -> Script<'_> {
    use Chat::{Group, Notes, With};
    let mut x = Script { s, items: Vec::new(), incoming: Vec::new() };

    // Mia: lively chat with photo, voice messages, sticker, quote, reactions, an edit; two unread.
    let c = With("mia");
    x.text("mia", c, at(2, 18, 2), "Hast du am Wochenende schon was vor?");
    let m2 = x.text("me", c, at(2, 18, 10), "Samstag bin ich wandern, Sonntag noch frei");
    let m3 = x.text("mia", c, at(2, 18, 11), "Dann Sonntag Brunch bei mir? 🥐");
    x.react("me", c, m3, "❤️");
    let m4 = x.text("me", c, at(2, 18, 15), "Sehr gerne!");
    x.text("mia", c, at(1, 9, 40), "Guten Morgen ☀️ Ich hab das Rezept für die Shakshuka gefunden");
    let food = x.photo(Photo::Food, 800, 600, 7, "");
    let food = x.with("mia", c, at(1, 9, 41), "", |dm| dm.attachments = vec![food]);
    x.react("me", c, food, "😍");
    let m5 = x.text("me", c, at(1, 12, 5), "Sieht super aus. Bringe frisches Brot mit");
    let m6 = x.text("me", c, at(1, 12, 6), "Und O-Saft, falls du keiner hast");
    {
        let mut dm = x.base(c, at(1, 12, 7));
        dm.body = Some("Und O-Saft, falls du keinen hast".into());
        let edit = EditMessage { target_sent_timestamp: Some(m6.1), data_message: Some(dm) };
        let sent = sync_message::Sent {
            destination_service_id: Some(x.aci_of("mia").service_id_string()),
            timestamp: Some(at(1, 12, 7)),
            edit_message: Some(edit),
            ..Default::default()
        };
        let me = s.me;
        x.push(me, at(1, 12, 7), SyncMessage { content: Some(sync_message::Content::Sent(sent)), ..Default::default() }.into());
    }
    x.text("mia", c, ago(95), "Kommst du heute Abend noch zum Konzert im Park?");
    let v1 = x.voice(7400, 1);
    x.with("mia", c, ago(94), "", |dm| dm.attachments = vec![v1]);
    let v2 = x.voice(3100, 2);
    let m7 = x.with("me", c, ago(90), "", |dm| dm.attachments = vec![v2]);
    let sticker = x.sticker(500, 1);
    x.with("mia", c, ago(89), "", |dm| dm.sticker = Some(sticker));
    let m8 = x.text("me", c, ago(80), "Ich versuch's, muss aber vorher noch das Rad aus der Werkstatt holen");
    x.receipt("mia", true, &[m2, m4, m5, m6, m7, m8]);
    let q = Script::quote(m8, "Ich versuch's, muss aber vorher noch das Rad aus der Werkstatt holen");
    x.story("mia", ago(300), "Erster Tag im neuen Atelier 🎨", 0xff7e57c2);
    let me = s.me;
    x.with("mia", c, ago(250), "Wie schön, wo war das?", |dm| {
        dm.story_context = Some(data_message::StoryContext {
            author_aci: Some(me.service_id_string()),
            sent_timestamp: Some(ago(400)),
            author_aci_binary: None,
        })
    });
    let secret = x.photo(Photo::Sunset, 800, 600, 31, "");
    x.with("mia", c, ago(30), "", |dm| {
        dm.attachments = vec![secret];
        dm.is_view_once = Some(true);
    });
    x.with("mia", c, ago(14), "Die schließen um 18 Uhr, oder? Sonst kann ich dich auch abholen 🚲", |dm| dm.quote = Some(q));
    x.text("mia", c, ago(12), "Und bring eine Jacke mit, es soll kühl werden");

    // Hiking group: many messages (paging), photos, quote, reactions; five unread.
    let g = Group("hike");
    x.group_update("lena", "hike", at(40, 19, 0));
    const FILLER: [&str; 10] = [
        "Wer ist beim nächsten Mal dabei?", "Ich!", "Bin dabei 👍", "Treffpunkt wie immer?", "Ja, 8:30 am Bahnhof",
        "Ich bringe Kaffee mit", "Wetter sieht gut aus", "Hat jemand Stöcke übrig?", "Ich hab zwei Paar", "Super, danke!",
    ];
    const WHO: [&str; 5] = ["lena", "ben", "jonas", "clara", "me"];
    for i in 0..60u64 {
        let who = WHO[(i as usize * 7) % WHO.len()];
        x.text(who, g, at(30 - i / 3, 9 + (i % 3) * 4, (i * 13) % 60), FILLER[i as usize % FILLER.len()]);
    }
    x.text("lena", g, at(3, 19, 30), "Samstag geht's auf den Brocken! Wer kommt mit?");
    let ich = x.text("me", g, at(3, 19, 42), "Ich bin dabei");
    x.react("lena", g, ich, "🎉");
    x.text("ben", g, at(3, 20, 1), "Ich auch, sofern ich den frühen Zug schaffe 😅");
    let plan = x.text("lena", g, ago(180), "Treffpunkt 8:30 am Bahnhof Bad Harzburg. Strecke ca. 18 km, 900 hm.");
    for who in ["ben", "jonas", "me"] {
        x.react(who, g, plan, "👍");
    }
    let lake = x.photo(Photo::Lake, 960, 640, 17, "Letztes Jahr am Oderteich, zur Einstimmung");
    let lake = x.with("clara", g, ago(150), "", |dm| dm.attachments = vec![lake]);
    x.react("lena", g, lake, "😍");
    x.react("me", g, lake, "😍");
    x.react("ben", g, lake, "🏔️");
    let (me_at, ben_at) = (x.mention("me", 28), x.mention("ben", 30));
    x.with("lena", g, ago(125), "Wer hat noch Platz im Auto? \u{fffc} \u{fffc}", |dm| dm.body_ranges = vec![me_at, ben_at]);
    x.with("jonas", g, ago(118), "Bitte unbedingt Stirnlampen einpacken", |dm| {
        dm.body_ranges = vec![Script::style(6, 9, body_range::Style::Bold)]
    });
    let start = x.poll("ben", g, ago(110), "Wann fahren wir los?", &["7:00", "7:30", "8:00"], false);
    for (who, option) in [("lena", 1), ("jonas", 1), ("clara", 2)] {
        x.vote(who, g, start, &[option]);
    }
    let sticker = x.sticker(510, 1);
    x.with("ben", g, ago(108), "", |dm| dm.sticker = Some(sticker));
    x.with("clara", g, ago(100), "Überraschung am Gipfel: Kuchen 🎂", |dm| {
        dm.body_ranges = vec![Script::style(24, 9, body_range::Style::Spoiler)]
    });
    let rq = x.text("jonas", g, ago(70), "Muss ich Grödel mitnehmen oder ist oben schon alles frei?");
    let q = Script::quote(rq, "Muss ich Grödel mitnehmen oder ist oben schon alles frei?");
    x.with("lena", g, ago(64), "Oben liegt noch Schnee, lieber mitnehmen", |dm| dm.quote = Some(q));
    x.text("ben", g, ago(40), "Ich hab noch ein Paar übrig, falls jemand braucht");
    let forest = x.photo(Photo::Forest, 600, 800, 23, "");
    x.with("clara", g, ago(33), "Vom letzten Mal im Ilsetal", |dm| dm.attachments = vec![forest]);
    x.text("jonas", g, ago(31), "Wie schön! 🌲");

    // Jonas: a file, a deleted message, delivered but not read.
    let c = With("jonas");
    x.text("jonas", c, at(1, 16, 20), "Kannst du dir den Vertrag für die WG nochmal anschauen?");
    let file = s.attachment(pdf("Mietvertrag (Entwurf)"), "application/pdf", Some("Mietvertrag-Entwurf.pdf"), (0, 0), 0);
    x.with("jonas", c, at(1, 16, 21), "", |dm| dm.attachments = vec![file]);
    x.with("jonas", c, at(1, 16, 22), "", |dm| {
        dm.contact = vec![data_message::Contact {
            name: Some(data_message::contact::Name {
                given_name: Some("Hausverwaltung".into()),
                family_name: Some("Schmidt".into()),
                ..Default::default()
            }),
            number: vec![data_message::contact::Phone {
                value: Some("+4915100000199".into()),
                r#type: Some(data_message::contact::phone::Type::Work.into()),
                label: None,
            }],
            organization: Some("Hausverwaltung Schmidt".into()),
            ..Default::default()
        }]
    });
    let oops = x.text("jonas", c, at(1, 16, 23), "Ups, falscher Chat");
    x.with("jonas", c, at(1, 16, 24), "", |dm| {
        dm.delete = Some(data_message::Delete { target_sent_timestamp: Some(oops.1) })
    });
    let j1 = x.text("me", c, at(1, 21, 4), "Mach ich heute Abend");
    x.receipt("jonas", true, &[j1]);
    let j2 = x.text("me", c, at(1, 21, 5), "Paragraph 4 mit der Kaution würde ich nochmal nachfragen");
    x.receipt("jonas", false, &[j2]);

    // Family group (muted later).
    let g = Group("family");
    x.text("mama", g, at(2, 10, 0), "Wer kommt am Sonntag zum Kaffee?");
    let h = x.text("hanna", g, at(2, 10, 12), "Ich bringe Kuchen mit 🍰");
    x.react("mama", g, h, "❤️");
    x.react("papa", g, h, "❤️");
    x.text("papa", g, at(2, 11, 30), "Bilder vom Ausflug");
    let sunset = x.photo(Photo::Sunset, 960, 640, 3, "");
    x.with("papa", g, at(2, 11, 31), "", |dm| dm.attachments = vec![sunset]);
    x.text("me", g, at(2, 12, 2), "Wunderschön!");
    x.with("papa", g, at(2, 19, 0), "", |dm| {
        dm.group_call_update = Some(data_message::GroupCallUpdate { era_id: Some("demo".into()) })
    });

    // Note to self.
    x.text("me", Notes, at(3, 8, 15), "Einkaufen: Hafermilch, Tomaten, Feta, Brot");
    x.text("me", Notes, at(3, 8, 16), "WLAN Gäste: siehe Zettel am Kühlschrank");

    // Lena: disappearing messages switched on by her.
    let c = With("lena");
    x.text("lena", c, at(5, 17, 0), "Danke fürs Ausleihen vom Zelt!");
    let l1 = x.text("me", c, at(5, 17, 10), "Gerne, war ja trocken 😄");
    x.receipt("lena", true, &[l1]);
    const WEEK: u32 = 7 * 24 * 3600;
    x.with("lena", c, at(4, 20, 0), "", |dm| {
        dm.flags = Some(crate::receive::FLAG_EXPIRATION_TIMER_UPDATE);
        dm.expire_timer = Some(WEEK);
        dm.expire_timer_version = Some(2);
    });
    let timer = |dm: &mut DataMessage| {
        dm.expire_timer = Some(WEEK);
        dm.expire_timer_version = Some(2);
    };
    x.with("lena", c, at(4, 20, 1), "Hab mal verschwindende Nachrichten angemacht", timer);
    let l2 = x.with("me", c, at(4, 20, 3), "Gute Idee 👍", timer);
    x.receipt("lena", true, &[l2]);

    // Finn: found by username, a draft follows.
    let c = With("finn");
    x.text("finn", c, at(6, 14, 2), "Hi, hier ist Finn vom Repair-Café");
    let f1 = x.text("me", c, at(6, 14, 30), "Hallo Finn! Danke für die Hilfe mit dem Toaster");
    x.receipt("finn", true, &[f1]);
    let repair = format!("Magst du samstags mithelfen? Hier ist unsere Helfergruppe, ich schalte dich dann frei: {}", invite_link("repair"));
    x.text("finn", c, at(6, 14, 41), &repair);

    // Balcony solar group: I am admin.
    let g = Group("solar");
    x.group_update("me", "solar", at(9, 20, 0));
    x.text("me", g, at(9, 20, 2), "Hier sammeln wir die Bestellungen. Bitte bis Freitag melden!");
    let power = x.poll("me", g, at(8, 8, 0), "Welche Leistung soll das Set haben?", &["400 W", "800 W"], true);
    for (who, options) in [("emma", &[0][..]), ("david", &[1]), ("paul", &[0, 1])] {
        x.vote(who, g, power, options);
    }
    x.text("emma", g, at(8, 8, 30), "Ich nehme ein Set mit 2 Modulen");
    let meet = x.poll("emma", g, at(8, 9, 0), "Sammelbestellung abholen am …", &["Samstag", "Sonntag"], false);
    for (who, option) in [("me", 0), ("david", 0), ("paul", 1)] {
        x.vote(who, g, meet, &[option]);
    }
    x.end_poll("emma", g, meet, at(8, 12, 0));
    x.text("david", g, at(7, 19, 5), "Für mich eins mit Speicher, falls das geht");
    x.text("ghost", g, at(7, 20, 12), "Ich wäre auch dabei, 1 Set bitte");
    x.text("paul", g, at(7, 21, 0), "Ich auch!");
    x.text("me", g, at(6, 22, 40), "Liste ist aktualisiert, Zahlung bitte bis Montag");

    // Kai: number only, no profile name (an address book entry without name).
    let c = With("kai");
    x.text("kai", c, at(10, 18, 30), "Hi, hier ist Kai, wir haben uns beim Flohmarkt kennengelernt");
    x.text("me", c, at(10, 18, 45), "Hallo Kai! Klar, der mit dem Plattenspieler 😄");

    // Emma, older.
    let c = With("emma");
    x.text("emma", c, at(14, 11, 0), "Hast du noch die Nummer vom Elektriker?");
    let e1 = x.text("me", c, at(14, 11, 20), "Schick ich dir gleich");
    x.receipt("emma", true, &[e1]);
    let run = format!("Komm doch mal zum Lauftreff mit! {}", invite_link("run"));
    x.text("emma", c, at(13, 9, 5), &run);

    // Archived later: David and the moving group.
    x.text("david", With("david"), at(60, 9, 0), "Danke nochmal für die Hilfe beim Umzug!");
    let city = x.photo(Photo::City, 960, 640, 5, "");
    x.with("ben", Group("move"), at(45, 21, 0), "Geschafft! Blick vom neuen Balkon", |dm| dm.attachments = vec![city]);

    x.read_state(&[(With("mia"), 2), (Group("hike"), 5)]);
    x
}

// --------------------------------------------------------------------------------------------- filling

/// Stores what presage stores before it hands an item out: the sender's profile key.
pub(crate) async fn remember_profile_key(store: &presage_store_sqlite::SqliteStore, item: &Received) {
    let Received::Content(c) = item else { return };
    let ContentBody::DataMessage(dm) = &c.body else { return };
    let Some(key) = dm.profile_key.as_deref().and_then(|k| <[u8; 32]>::try_from(k).ok()) else { return };
    let mut store = store.clone();
    if let Err(e) = store.upsert_profile_key(&c.metadata.sender.raw_uuid(), ProfileKey::create(key)).await {
        tracing::warn!(error = %e, "cannot store profile key");
    }
}

/// Protocol state of a freshly linked or registered device: own identity keys, and the identities of the
/// people (as if sessions with them existed).
pub(crate) async fn provision_store(server: &Server, store: &mut presage_store_sqlite::SqliteStore) -> Result<()> {
    let mut rng = StdRng::seed_from_u64(1);
    store.set_aci_identity_key_pair(IdentityKeyPair::generate(&mut rng)).await?;
    store.set_pni_identity_key_pair(IdentityKeyPair::generate(&mut rng)).await?;
    for p in &server.people {
        let identity = IdentityKeyPair::generate(&mut StdRng::seed_from_u64(p.seed));
        let address = ProtocolAddress::new(p.aci.service_id_string(), 1u8.try_into()?);
        store.aci_protocol_store().save_identity(&address, identity.identity_key()).await?;
    }
    Ok(())
}

/// Fills a new demo account the way a real linked device learns its data.
pub(crate) async fn fill(core: &Rc<Core>, server: &Rc<Server>) -> Result<()> {
    add_groups(server);
    server.seed_storage(storage_seed(server));
    crate::sync::contacts_received(core, true, Some(contact_sync(&server.people))).await;
    crate::storage::sync_now(core).await;
    for item in history(server).items {
        remember_profile_key(&core.store, &item).await;
        if let Received::Content(c) = &item {
            crate::receive::ingest(core, c).await?;
        }
    }
    for body in [blocked_sync(&server.people), config_sync()] {
        crate::receive::ingest(core, &server.content(server.me, 1, now_ms() as u64, body.into())).await?;
    }
    // The primary device announces its installed sticker pack with the settings; presage stores it whole.
    if let Some(pack) = sticker_pack(&pack_id(PACKS[0].0)) {
        core.store.clone().add_sticker_pack(&pack).await?;
    }

    // Mia's safety number changed (she is the newest chat anyway): known identity first, then a new one.
    crate::profile::refresh_identities(core).await;
    let mia = server.person_by_key("mia");
    let address = ProtocolAddress::new(mia.aci.service_id_string(), 1u8.try_into()?);
    let new_identity = IdentityKeyPair::generate(&mut StdRng::seed_from_u64(mia.seed + 1000));
    core.store.aci_protocol_store().save_identity(&address, new_identity.identity_key()).await?;
    crate::profile::refresh_identities(core).await;

    // State of the chats: archived on the phone after their last messages, the rest here.
    let thread = |k: &str| crate::ids::contact_thread(&server.person_by_key(k).aci.service_id_string());
    for t in [thread("david"), crate::ids::group_thread(&master_key(group_spec("move")))] {
        server.phone_state(&t, None, Some(true))?;
    }
    crate::storage::sync_now(core).await;
    crate::profile::verify_identity(core, &json!({"aci": server.person_by_key("mia").aci.service_id_string(), "verified": true})).await?;
    crate::send::set_draft(core, &json!({"thread": thread("finn"), "text": "Kannst du mir die Adresse vom"}))?;
    // Robert (address book) has no Signal account any more: this message fails once the device is online.
    crate::send::send(core, &json!({"thread": thread("robert"), "body": "Bist du noch dabei?"})).await?;
    // A message scheduled on this device (Signal keeps them local): Lena's birthday tomorrow morning.
    crate::scheduled::schedule(core, &json!({"thread": thread("lena"), "at": at(0, 8, 0) as i64 + DAY as i64,
        "body": "Alles Gute zum Geburtstag! 🎂"}))?;

    settle(core).await;
    Ok(())
}

/// Waits until profile fetches and downloads started by the history are done.
async fn settle(core: &Core) {
    for _ in 0..400 {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        if !core.profile_worker.get() && crate::attachments::downloads_running() == 0 {
            break;
        }
    }
    // Group avatars are written by tasks of their own.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
}

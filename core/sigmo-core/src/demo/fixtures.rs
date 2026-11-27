// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sample people, groups and history of the demo account. The history reaches the timeline the way a real
//! account's does: as contact sync, storage service records and incoming or synced messages, handed to the
//! receive processing of the core.

use std::rc::Rc;

use anyhow::Result;
use presage::libsignal_service::content::ContentBody;
use presage::libsignal_service::groups_v2::{self as gv2, AccessControl, AccessRequired, Member, PendingMember, Role, Timer};
use presage::libsignal_service::proto::{
    data_message, receipt_message, sync_message, ContactRecord, DataMessage, EditMessage, GroupContextV2,
    ReceiptMessage, SyncMessage,
};
use presage::libsignal_service::protocol::{Aci, IdentityKeyPair, IdentityKeyStore, ProtocolAddress, ServiceId};
use presage::libsignal_service::zkgroup::profiles::ProfileKey;
use presage::model::contacts::Contact;
use presage::model::messages::Received;
use presage::store::{ContentsStore, StateStore, Store};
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

fn aci(n: u64) -> Aci {
    let b = seed_bytes(n);
    Aci::from(uuid::Builder::from_random_bytes(b[..16].try_into().expect("16 bytes")).into_uuid())
}

/// A person of the demo world.
pub struct Person {
    pub key: &'static str,
    pub aci: Aci,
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

/// Contact records of the storage service: address book names, numbers and profile keys.
pub fn storage_records(people: &[Person]) -> Vec<ContactRecord> {
    people
        .iter()
        .filter(|p| p.in_address_book)
        .map(|p| ContactRecord {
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
        })
        .collect()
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
    invite_link: bool,
}

const GROUPS: [GroupSpec; 4] = [
    GroupSpec {
        key: "hike",
        title: "Wandergruppe Harz",
        description: "Monatliche Touren im Harz. Treffpunkt meistens Bahnhof Bad Harzburg.",
        avatar: Some((Avatar::Mountains, [0x8f, 0xc3, 0xe8], [0xf2, 0xc1, 0x8d], 31)),
        members: &["!me", "!lena", "ben", "jonas", "clara"],
        pending: &["paul"],
        invite_link: true,
    },
    GroupSpec {
        key: "family",
        title: "Familie",
        description: "",
        avatar: Some((Avatar::Sun, [0xff, 0xc8, 0x6b], [0xe0, 0x6b, 0x4d], 9)),
        members: &["me", "!mama", "papa", "hanna"],
        pending: &[],
        invite_link: false,
    },
    GroupSpec {
        key: "solar",
        title: "Balkonkraftwerk Sammelbestellung",
        description: "Sammelbestellung für die Nachbarschaft. Lieferung voraussichtlich Ende des Monats.",
        avatar: None,
        members: &["!me", "david", "emma", "paul", "ghost"],
        pending: &[],
        invite_link: true,
    },
    GroupSpec {
        key: "move",
        title: "Umzug Oktober",
        description: "",
        avatar: Some((Avatar::Bokeh, [0x6b, 0x8e, 0xd6], [0x45, 0xb0, 0xa0], 41)),
        members: &["me", "!david", "ben"],
        pending: &[],
        invite_link: false,
    },
];

fn master_key(spec: &GroupSpec) -> [u8; 32] {
    let n = GROUPS.iter().position(|g| g.key == spec.key).unwrap_or(0) as u64;
    seed_bytes(300 + n)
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
                add_from_invite_link: if spec.invite_link { AccessRequired::Any } else { AccessRequired::Unsatisfiable },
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
            invite_link_password: if spec.invite_link { seed_bytes(400)[..16].to_vec() } else { Vec::new() },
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
        let (aci, visible) = (p.aci, dm.body.is_some() || !dm.attachments.is_empty() || dm.sticker.is_some());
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
    let sticker = s.attachment(media::sticker([0xff, 0xc8, 0x3d]), "image/png", None, (512, 512), 0);
    x.with("mia", c, ago(89), "", |dm| {
        dm.sticker = Some(data_message::Sticker {
            pack_id: Some(seed_bytes(500)[..16].to_vec()),
            pack_key: Some(seed_bytes(501).to_vec()),
            sticker_id: Some(1),
            data: Some(sticker),
            emoji: Some("😊".into()),
        })
    });
    let m8 = x.text("me", c, ago(80), "Ich versuch's, muss aber vorher noch das Rad aus der Werkstatt holen");
    x.receipt("mia", true, &[m2, m4, m5, m6, m7, m8]);
    let q = Script::quote(m8, "Ich versuch's, muss aber vorher noch das Rad aus der Werkstatt holen");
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

    // Balcony solar group: I am admin.
    let g = Group("solar");
    x.group_update("me", "solar", at(9, 20, 0));
    x.text("me", g, at(9, 20, 2), "Hier sammeln wir die Bestellungen. Bitte bis Freitag melden!");
    x.text("emma", g, at(8, 8, 30), "Ich nehme ein Set mit 2 Modulen");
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
    crate::sync::contacts_received(core, true, Some(contact_sync(&server.people))).await;
    crate::sync::read_storage(core).await;
    for item in history(server).items {
        remember_profile_key(&core.store, &item).await;
        if let Received::Content(c) = &item {
            crate::receive::ingest(core, c).await?;
        }
    }
    for body in [blocked_sync(&server.people), config_sync()] {
        crate::receive::ingest(core, &server.content(server.me, 1, now_ms() as u64, body.into())).await?;
    }

    // Mia's safety number changed (she is the newest chat anyway): known identity first, then a new one.
    crate::profile::refresh_identities(core).await;
    let mia = server.person_by_key("mia");
    let address = ProtocolAddress::new(mia.aci.service_id_string(), 1u8.try_into()?);
    let new_identity = IdentityKeyPair::generate(&mut StdRng::seed_from_u64(mia.seed + 1000));
    core.store.aci_protocol_store().save_identity(&address, new_identity.identity_key()).await?;
    crate::profile::refresh_identities(core).await;

    // Local state of the chats.
    let thread = |k: &str| crate::ids::contact_thread(&server.person_by_key(k).aci.service_id_string());
    let group = |k: &str| crate::ids::group_thread(&master_key(group_spec(k)));
    crate::profile::verify_identity(core, &json!({"aci": server.person_by_key("mia").aci.service_id_string(), "verified": true})).await?;
    crate::send::set_draft(core, &json!({"thread": thread("finn"), "text": "Kannst du mir die Adresse vom"}))?;
    crate::send::thread_mute(core, &json!({"thread": group("family"), "until": -1}))?;
    for t in [thread("david"), group("move")] {
        crate::send::thread_archive(core, &json!({"thread": t, "archived": true}))?;
    }
    // Robert (address book) has no Signal account any more: this message fails once the device is online.
    crate::send::send(core, &json!({"thread": thread("robert"), "body": "Bist du noch dabei?"})).await?;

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

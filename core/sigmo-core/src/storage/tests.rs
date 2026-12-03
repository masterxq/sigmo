// SPDX-License-Identifier: AGPL-3.0-or-later
//! The storage service against the demo service: chat state from the primary device's records, local changes
//! written back without losing what Sigmo does not know, changes of the phone, concurrent writes.

use std::rc::Rc;
use std::sync::{Arc, Mutex};

use presage::libsignal_service::prelude::ProtobufMessage;
use presage::libsignal_service::proto::{sync_message, SyncMessage};
use serde_json::{json, Value};

use super::*;
use crate::core::{Config, Emitter, EventSink};

struct Collect(Arc<Mutex<Vec<Value>>>);

impl EventSink for Collect {
    fn deliver(&self, json: &str) {
        self.0.lock().unwrap().push(serde_json::from_str(json).unwrap());
    }
}

struct Demo {
    _dir: tempfile::TempDir,
    core: Rc<Core>,
    events: Arc<Mutex<Vec<Value>>>,
}

impl Demo {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        crate::demo::claim_dir(dir.path()).unwrap();
        let config = Config {
            data_dir: dir.path().to_owned(),
            db_key: String::new(),
            servers: presage::libsignal_service::configuration::SignalServers::Staging,
            demo: Some(crate::demo::Options::parse("{}").unwrap()),
        };
        let timeline = Timeline::open(&dir.path().join("sigmo.db"), "").unwrap();
        let store = crate::core::open_store(&config).await.unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let core = Rc::new(Core::new(config, Emitter::new(Arc::new(Collect(events.clone()))), timeline, store));
        crate::account::load_on_start(&core).await;
        events.lock().unwrap().clear();
        Self { _dir: dir, core, events }
    }

    fn server(&self) -> Rc<crate::demo::Server> {
        self.core.demo.clone().unwrap()
    }

    fn thread(&self, title: &str) -> Value {
        let db = self.core.db.borrow();
        let mut all = db.query(&json!({"q": "threads"})).unwrap().as_array().unwrap().clone();
        all.extend(db.query(&json!({"q": "threads", "archived": true})).unwrap().as_array().unwrap().clone());
        all.into_iter().find(|t| t["title"] == title).unwrap_or_else(|| panic!("no thread {title}"))
    }

    fn id(&self, title: &str) -> String {
        self.thread(title)["id"].as_str().unwrap().to_owned()
    }

    /// The demo service's record of `thread` (kind, raw id, plaintext).
    fn record(&self, thread: &str) -> (i32, Vec<u8>, Vec<u8>) {
        let (_, all) = self.server().storage_records().unwrap();
        all.into_iter()
            .filter(|(_, kind, _)| records::is_tracked(*kind))
            .find(|(_, _, plain)| records::parse(plain).unwrap().thread.as_deref() == Some(thread))
            .map(|(raw, kind, plain)| (kind, raw, plain))
            .unwrap_or_else(|| panic!("no record of {thread}"))
    }

    fn server_state(&self, thread: &str) -> ChatState {
        records::parse(&self.record(thread).2).unwrap().state
    }

    fn pending_count(&self) -> i64 {
        self.core.db.borrow().conn().query_row("SELECT count(*) FROM storage_pending", [], |r| r.get(0)).unwrap()
    }

    fn queued_syncs(&self) -> Vec<SyncMessage> {
        let items = self.core.db.borrow().outbox_items().unwrap();
        items
            .iter()
            .filter(|i| i.kind == "sync")
            .map(|i| {
                let bytes = b64().decode(i.payload["proto"].as_str().unwrap()).unwrap();
                SyncMessage::decode(bytes.as_slice()).unwrap()
            })
            .collect()
    }

    fn cmd(&self, f: fn(&Rc<Core>, &Value) -> Result<Value>, args: Value) {
        f(&self.core, &args).unwrap();
    }
}

fn run<F: std::future::Future<Output = ()>>(f: F) {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&rt, f);
}

/// Bytes of a record the demo seeds as written by a newer client (field 111 = 1).
fn has_future_field(plain: &[u8]) -> bool {
    plain.windows(3).any(|w| w == [0xf8, 0x06, 0x01])
}

#[test]
fn linked_device_takes_the_chat_state_of_the_primary_device() {
    run(async {
        let d = Demo::new().await;
        assert_eq!(d.thread("Familie")["muted_until"], -1);
        assert_eq!(d.thread("Umzug Oktober")["archived"], true);
        assert_eq!(d.thread("David Becker")["archived"], true);
        assert_eq!(d.thread("Wandergruppe Harz")["muted_until"], 0);
        assert_eq!(d.pending_count(), 0);
        assert!(!state_unknown(&d.core));
        let groups = crate::sync::state_json(d.core.db.borrow().conn())["groups"].clone();
        assert_eq!((groups["state"].as_str(), groups["count"].as_i64()), (Some("done"), Some(4)));
    });
}

#[test]
fn a_chat_created_later_starts_with_the_state_of_its_record() {
    run(async {
        let d = Demo::new().await;
        // Paul has a contact record but no chat yet.
        let paul = d.core.demo.as_ref().unwrap().person_by_key("paul").aci.service_id_string();
        let thread = crate::ids::contact_thread(&paul);
        assert!(!d.core.db.borrow().thread_exists(&thread).unwrap());
        d.server().phone_state(&thread, Some(-1), Some(true)).unwrap();
        sync_now(&d.core).await;
        assert!(d.core.db.borrow().ensure_thread_of(&thread).unwrap());
        let t = d.core.db.borrow().thread_json(&thread).unwrap().unwrap();
        assert_eq!((t["muted_until"].as_i64(), t["archived"].as_bool()), (Some(-1), Some(true)));
    });
}

#[test]
fn local_changes_are_written_and_keep_unknown_fields() {
    run(async {
        let d = Demo::new().await;
        let hike = d.id("Wandergruppe Harz");
        let mia = d.id("Mia Hoffmann");
        let story_before = {
            let (_, all) = d.server().storage_records().unwrap();
            all.into_iter().find(|(_, kind, _)| *kind == 5).unwrap()
        };
        let version = d.server().storage_records().unwrap().0.version;
        d.cmd(crate::send::thread_mute, json!({"thread": hike, "until": -1}));
        d.cmd(crate::send::thread_archive, json!({"thread": mia, "archived": true}));
        d.cmd(crate::send::thread_archive, json!({"thread": "n:self", "archived": true}));
        assert_eq!(d.pending_count(), 3);
        // The interface heard about it at once, the other devices after the write.
        let events = std::mem::take(&mut *d.events.lock().unwrap());
        assert!(events.iter().any(|e| e["ev"] == "thread_updated" && e["thread"]["id"] == hike.as_str()));
        assert!(events.iter().any(|e| e["ev"] == "unread_total"));
        assert_eq!(d.server_state(&hike).muted_until, 0);

        sync_now(&d.core).await;
        assert_eq!(d.pending_count(), 0);
        assert_eq!(d.server_state(&hike), ChatState { muted_until: -1, archived: false, blocked: false, ..Default::default() });
        assert!(d.server_state(&mia).archived);
        assert!(d.server_state("n:self").archived);
        assert_eq!(records::parse(&d.record(&hike).2).unwrap().state.muted_until, -1);
        assert!(has_future_field(&d.record(&mia).2), "field of a newer client lost");
        assert!(has_future_field(&d.record("n:self").2), "field of a newer client lost");
        let (manifest, all) = d.server().storage_records().unwrap();
        assert_eq!(manifest.version, version + 1);
        assert_eq!(manifest.source_device, 3);
        assert!(all.contains(&story_before), "a record Sigmo does not read was changed");
        // The other devices are told to fetch.
        let fetch = d.queued_syncs().into_iter().any(|s| {
            matches!(s.content, Some(sync_message::Content::FetchLatest(f)) if f.r#type() == sync_message::fetch_latest::Type::StorageManifest)
        });
        assert!(fetch);

        // Nothing left to write: no new version.
        sync_now(&d.core).await;
        assert_eq!(d.server().storage_records().unwrap().0.version, version + 1);
    });
}

#[test]
fn changes_on_the_phone_arrive() {
    run(async {
        let d = Demo::new().await;
        let family = d.id("Familie");
        let hike = d.id("Wandergruppe Harz");
        d.server().phone_state(&family, Some(0), None).unwrap();
        d.server().phone_state(&hike, None, Some(true)).unwrap();
        // The phone's notice, as the receive loop gets it.
        let notice = SyncMessage {
            content: Some(sync_message::Content::FetchLatest(sync_message::FetchLatest {
                r#type: Some(sync_message::fetch_latest::Type::StorageManifest.into()),
            })),
            ..Default::default()
        };
        let server = d.server();
        let content = server.content(server.me(), 1, now_ms() as u64, notice.into());
        crate::receive::ingest(&d.core, &content).await.unwrap();
        for _ in 0..200 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            if !d.core.storage_running.get() {
                break;
            }
        }
        assert_eq!(d.thread("Familie")["muted_until"], 0);
        assert_eq!(d.thread("Wandergruppe Harz")["archived"], true);
        let events = d.events.lock().unwrap().clone();
        assert!(events.iter().any(|e| e["ev"] == "thread_updated" && e["thread"]["id"] == family.as_str()));
        assert!(events.iter().any(|e| e["ev"] == "unread_total"));
        // A routine read does not show up as first sync.
        assert!(!events.iter().any(|e| e["ev"] == "sync" && e["state"] == "running"));
    });
}

#[test]
fn concurrent_changes_of_phone_and_sigmo_both_stay() {
    run(async {
        let d = Demo::new().await;
        let hike = d.id("Wandergruppe Harz");
        let version = d.server().storage_records().unwrap().0.version;
        d.cmd(crate::send::thread_archive, json!({"thread": hike, "archived": true}));
        let stale = mirrored_manifest(&d.core).unwrap();
        // Meanwhile the phone mutes the same group and unarchives it.
        d.server().phone_state(&hike, Some(-1), Some(false)).unwrap();

        let net = d.core.net().unwrap();
        let storage = net.storage().await.unwrap();
        let key = net.storage_keys(&d.core.store).await.unwrap()[0];
        let written = write(&d.core, &storage, &key, &stale, 3, local::Changes::default(), false).await.unwrap();
        assert!(matches!(written, Written::Conflict));
        assert_eq!(d.pending_count(), 1);

        sync_now(&d.core).await;
        // The phone's mute arrived, our archiving (newer here, not written yet) won over its unarchiving.
        assert_eq!(d.thread("Wandergruppe Harz")["muted_until"], -1);
        assert_eq!(d.thread("Wandergruppe Harz")["archived"], true);
        assert_eq!(d.server_state(&hike), ChatState { muted_until: -1, archived: true, blocked: false, ..Default::default() });
        // The phone's version, then ours.
        assert_eq!(d.server().storage_records().unwrap().0.version, version + 2);
        assert_eq!(d.pending_count(), 0);
    });
}

#[test]
fn block_goes_to_the_storage_service_and_the_block_list() {
    run(async {
        let d = Demo::new().await;
        let emma = d.id("Emma Klein");
        let aci = emma.strip_prefix("c:").unwrap().to_owned();
        crate::profile::block(&d.core, &json!({"aci": aci, "blocked": true})).await.unwrap();
        assert_eq!(d.thread("Emma Klein")["blocked"], true);
        assert!(d.queued_syncs().iter().any(|s| matches!(s.content, Some(sync_message::Content::Blocked(_)))));
        // A block list from the phone that does not know it yet does not undo it before it is written.
        let blocked = sync_message::Blocked::default();
        crate::profile::apply_blocked_sync(&d.core, &blocked);
        assert_eq!(d.thread("Emma Klein")["blocked"], true);
        sync_now(&d.core).await;
        assert!(d.server_state(&emma).blocked);
    });
}

#[test]
fn a_chat_without_record_keeps_its_change_pending() {
    run(async {
        let d = Demo::new().await;
        // Finn (found by username) is not in the address book of the phone: no contact record.
        let finn = d.core.demo.as_ref().unwrap().person_by_key("finn").aci.service_id_string();
        let thread = crate::ids::contact_thread(&finn);
        d.core.db.borrow().ensure_thread_of(&thread).unwrap();
        let version = d.server().storage_records().unwrap().0.version;
        d.cmd(crate::send::thread_mute, json!({"thread": thread, "until": -1}));
        sync_now(&d.core).await;
        assert_eq!(d.pending_count(), 1);
        assert_eq!(d.server().storage_records().unwrap().0.version, version);
    });
}

#[test]
fn contact_record_fields() {
    use presage::libsignal_service::proto::contact_record::Name;
    let aci = uuid::Uuid::new_v4();
    let mut r = ContactRecord {
        aci_binary: aci.as_bytes().to_vec(),
        e164: "+4915112345678".into(),
        given_name: "Gisela".into(),
        family_name: "M".into(),
        system_given_name: "Mama".into(),
        profile_key: vec![7u8; 32],
        ..Default::default()
    };
    let (a, name, profile, number, _, key) = contact_fields(&r).unwrap();
    assert_eq!((a.as_str(), name.as_str(), profile.as_str(), number.as_str()), (aci.to_string().as_str(), "Mama", "Gisela M", "+4915112345678"));
    assert_eq!(key, Some([7u8; 32]));
    r.nickname = Some(Name { given: "Mutti".into(), family: String::new() });
    assert_eq!(contact_fields(&r).unwrap().1, "Mutti");
    r.hidden = true;
    assert!(contact_fields(&r).is_none());
    assert!(contact_fields(&ContactRecord::default()).is_none());
}

#[test]
fn a_deleted_group_chat_stays_deleted_until_a_message_comes() {
    use presage::libsignal_service::proto::{DataMessage, GroupContextV2};
    run(async {
        let d = Demo::new().await;
        let family = d.id("Familie");
        crate::send::thread_delete(&d.core, &json!({"thread": family})).unwrap();
        let events = std::mem::take(&mut *d.events.lock().unwrap());
        assert!(events.iter().any(|e| e["ev"] == "thread_removed" && e["thread"] == family.as_str()));
        assert!(events.iter().any(|e| e["ev"] == "notify_clear" && e["thread"] == family.as_str()));
        let visible = |d: &Demo| d.core.db.borrow().thread_json(&family).unwrap().is_some();

        // Mirroring the groups (start, storage service) does not bring it back; its state is kept and followed.
        crate::groups::sync_all_from_store(&d.core).await;
        d.server().phone_state(&family, Some(0), None).unwrap();
        sync_now(&d.core).await;
        assert!(!visible(&d));
        assert!(!d.core.db.borrow().thread_muted(&family, now_ms()).unwrap());
        assert!(!d.events.lock().unwrap().iter().any(|e| e["ev"] == "thread_updated" && e["thread"]["id"] == family.as_str()));

        // A new message does, with the group as it is.
        let (mk, revision) = {
            let db = d.core.db.borrow();
            (db.thread_master_key(&family).unwrap().unwrap(), db.thread_revision(&family).unwrap().unwrap())
        };
        let server = d.server();
        let mama = server.person_by_key("mama").aci;
        let dm = DataMessage {
            body: Some("Wieder da?".into()),
            timestamp: Some(now_ms() as u64),
            group_v2: Some(GroupContextV2 { master_key: Some(mk), revision: Some(revision as u32), group_change: None }),
            ..Default::default()
        };
        crate::receive::ingest(&d.core, &server.content(mama, 1, now_ms() as u64, dm.into())).await.unwrap();
        let t = d.thread("Familie");
        assert_eq!((t["unread"].as_i64(), t["member_count"].as_i64()), (Some(1), Some(4)));
    });
}

#[test]
fn notifications_follow_the_shared_state() {
    run(async {
        let d = Demo::new().await;
        let hike = d.id("Wandergruppe Harz");
        let clears = |d: &Demo| {
            std::mem::take(&mut *d.events.lock().unwrap()).iter().filter(|e| e["ev"] == "notify_clear" && e["thread"] == hike.as_str()).count()
        };
        // Archived on the phone: the notification stays.
        d.server().phone_state(&hike, None, Some(true)).unwrap();
        sync_now(&d.core).await;
        assert_eq!(clears(&d), 0);
        // Muted on the phone: it goes.
        d.server().phone_state(&hike, Some(-1), None).unwrap();
        sync_now(&d.core).await;
        assert_eq!(clears(&d), 1);
        // Unmuting brings nothing back and clears nothing.
        d.cmd(crate::send::thread_mute, json!({"thread": hike, "until": 0}));
        assert_eq!(clears(&d), 0);
    });
}

/// The demo account as primary device: no storage service data yet (or `manifest`), nothing mirrored.
async fn as_primary(d: &Demo, manifest: Option<StorageManifest>) {
    d.core.db.borrow().kv_set("primary", "1").unwrap();
    d.server().set_storage(manifest);
    forget_mirror(&d.core).unwrap();
}

/// Records on the demo service by kind.
fn records_of(d: &Demo, kind: i32) -> Vec<records::Parsed> {
    let (_, all) = d.server().storage_records().unwrap();
    all.iter().filter(|(_, k, _)| *k == kind).map(|(_, _, plain)| records::parse(plain).unwrap()).collect()
}

#[test]
fn the_primary_device_creates_and_keeps_the_storage_service() {
    run(async {
        let d = Demo::new().await;
        as_primary(&d, None).await;
        d.cmd(crate::send::thread_mute, json!({"thread": d.id("Wandergruppe Harz"), "until": -1}));
        assert!(local::outdated(&d.core).await);
        sync_now(&d.core).await;

        // Every group of the account, the contacts with what the account knows of them, the account itself.
        let groups = records_of(&d, records::GROUP_V2);
        let member_groups: i64 = d.core.db.borrow().conn()
            .query_row("SELECT count(*) FROM threads WHERE kind = 'group' AND left_group = 0 AND join_requested = 0", [], |r| r.get(0))
            .unwrap();
        assert_eq!(groups.len() as i64, member_groups);
        let hike = groups.iter().find(|g| g.thread.as_deref() == Some(d.id("Wandergruppe Harz").as_str())).unwrap();
        assert_eq!(hike.state.muted_until, -1, "the pending change is in the new record");
        assert_eq!(d.pending_count(), 0);
        let contacts = records_of(&d, records::CONTACT);
        let server = d.server();
        let mia = server.person_by_key("mia");
        let record = contacts.iter().find_map(|c| c.contact.clone().filter(|r| r.aci == mia.aci.service_id_string())).unwrap();
        assert_eq!(record.profile_key, mia.profile_key.get_bytes().to_vec());
        assert_eq!(record.e164, mia.number);
        assert!(record.whitelisted);
        assert_eq!(records_of(&d, records::ACCOUNT).len(), 1);
        assert!(!local::outdated(&d.core).await);

        // Nothing new: no write.
        let version = d.server().storage_records().unwrap().0.version;
        sync_now(&d.core).await;
        assert_eq!(d.server().storage_records().unwrap().0.version, version);

        // A contact's new profile key replaces the old one in its record.
        let key = presage::libsignal_service::zkgroup::profiles::ProfileKey::create([7; 32]);
        d.core.store.clone().upsert_profile_key(&Uuid::from(mia.aci), key).await.unwrap();
        assert!(local::outdated(&d.core).await);
        sync_now(&d.core).await;
        let contacts = records_of(&d, records::CONTACT);
        let record = contacts.iter().find_map(|c| c.contact.clone().filter(|r| r.aci == mia.aci.service_id_string())).unwrap();
        assert_eq!(record.profile_key, vec![7; 32]);
        assert_eq!(records_of(&d, records::CONTACT).len(), contacts.len());

        // Data that does not decrypt with the account's keys (an earlier registration) is replaced.
        let foreign = StorageManifest { version: 9, value: StorageKey::from_master_key(&[1; 32]).encrypt_manifest(9, b"x") };
        as_primary(&d, Some(foreign)).await;
        sync_now(&d.core).await;
        let (manifest, _) = d.server().storage_records().unwrap();
        assert_eq!(manifest.version, 10);
        assert_eq!(records_of(&d, records::GROUP_V2).len() as i64, member_groups);
    });
}

#[test]
fn a_linked_device_creates_no_records() {
    run(async {
        let d = Demo::new().await;
        d.server().set_storage(None);
        forget_mirror(&d.core).unwrap();
        sync_now(&d.core).await;
        assert!(d.server().storage_records().is_err(), "a linked device does not create the storage service");
    });
}

#[test]
fn the_primary_device_writes_its_storage_service_when_the_queue_is_empty() {
    run(async {
        let d = Demo::new().await;
        as_primary(&d, None).await;
        crate::sync::on_queue_empty(&d.core);
        for _ in 0..200 {
            if d.server().storage_records().is_ok() && !d.core.storage_running.get() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(records_of(&d, records::ACCOUNT).len(), 1);
        assert!(!records_of(&d, records::GROUP_V2).is_empty());
    });
}

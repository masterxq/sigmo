// SPDX-License-Identifier: AGPL-3.0-or-later
//! Core-level tests without network: incoming content mapped to the timeline, and commands that only touch
//! the database and the outgoing queue (the core is never online here, so nothing is sent).

use std::rc::Rc;
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use chrono::{TimeZone, Utc};
use presage::libsignal_service::configuration::SignalServers;
use presage::libsignal_service::content::{Content, ContentBody, Metadata};
use presage::libsignal_service::prelude::phonenumber::PhoneNumber;
use presage::libsignal_service::proto::{
    data_message, receipt_message, sync_message, DataMessage, EditMessage, ReceiptMessage, SyncMessage,
};
use presage::libsignal_service::protocol::{Aci, DeviceId, ServiceId};
use presage::libsignal_service::zkgroup::profiles::ProfileKey;
use presage::manager::Registered;
use presage::store::StateStore;
use presage::Manager;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::core::{Config, Core, Emitter, EventSink};
use crate::net::Net;
use crate::timeline::Timeline;

struct Collect(Arc<Mutex<Vec<Value>>>);

impl EventSink for Collect {
    fn deliver(&self, json: &str) {
        self.0.lock().unwrap().push(serde_json::from_str(json).unwrap());
    }
}

pub(crate) struct Fixture {
    _dir: tempfile::TempDir,
    pub(crate) core: Rc<Core>,
    pub(crate) events: Arc<Mutex<Vec<Value>>>,
    pub(crate) me: Uuid,
    pub(crate) bob: Uuid,
}

impl Fixture {
    pub(crate) async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = Config { data_dir: dir.path().to_owned(), db_key: String::new(), servers: SignalServers::Staging, demo: None };
        let timeline = Timeline::open(&dir.path().join("sigmo.db"), "").unwrap();
        let mut store = crate::core::open_store(&config).await.unwrap();
        let me = Uuid::new_v4();
        let data = crate::presage_ext::registration_data(crate::presage_ext::NewPrimary {
            servers: SignalServers::Staging,
            phone_number: &PhoneNumber::from_str("+4915100000001").unwrap(),
            aci: me,
            pni: Uuid::new_v4(),
            password: "pw",
            registration_id: 1,
            pni_registration_id: 2,
            profile_key: ProfileKey::create([1u8; 32]),
        })
        .unwrap();
        store.save_registration_data(&data).await.unwrap();
        let manager: Manager<_, Registered> = Manager::load_registered(store.clone()).await.unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let core = Rc::new(Core::new(config, Emitter::new(Arc::new(Collect(events.clone()))), timeline, store));
        core.db.borrow_mut().set_self_aci(&me.to_string()).unwrap();
        *core.net.borrow_mut() = Some(Net::Signal(manager));
        Self { _dir: dir, core, events, me, bob: Uuid::new_v4() }
    }

    pub(crate) fn content(&self, sender: Uuid, ts: u64, body: ContentBody) -> Content {
        Content {
            metadata: Metadata {
                sender: ServiceId::Aci(Aci::from(sender)),
                destination: ServiceId::Aci(Aci::from(self.me)),
                sender_device: DeviceId::try_from(1u8).unwrap(),
                pni_verified: None,
                client_timestamp: Utc.timestamp_millis_opt(ts as i64).unwrap(),
                server_timestamp: Utc.timestamp_millis_opt(ts as i64 + 5).unwrap(),
                needs_receipt: false,
                unidentified_sender: true,
                was_plaintext: false,
                server_guid: None,
            },
            body,
        }
    }

    pub(crate) fn text(&self, ts: u64, body: &str) -> Content {
        self.content(
            self.bob,
            ts,
            DataMessage { body: Some(body.into()), timestamp: Some(ts), ..Default::default() }.into(),
        )
    }

    pub(crate) fn bob_thread(&self) -> String {
        format!("c:{}", self.bob)
    }

    pub(crate) fn take_events(&self) -> Vec<Value> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }

    pub(crate) fn names(events: &[Value]) -> Vec<String> {
        events.iter().map(|e| e["ev"].as_str().unwrap_or_default().to_owned()).collect()
    }

    pub(crate) fn query(&self, q: Value) -> Value {
        self.core.db.borrow().query(&q).unwrap()
    }
}

pub(crate) fn run<F: std::future::Future<Output = ()>>(f: F) {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&rt, f);
}

#[test]
fn incoming_text_reaction_edit_delete() {
    run(async {
        let f = Fixture::new().await;
        crate::receive::ingest(&f.core, &f.text(1000, "hello")).await.unwrap();
        let ev = f.take_events();
        let names = Fixture::names(&ev);
        assert!(names.contains(&"message_new".to_owned()));
        assert!(names.contains(&"notify".to_owned()));
        assert!(ev.iter().any(|e| e["ev"] == "unread_total" && e["count"] == 1));
        let msgs = f.query(json!({"q": "messages", "thread": f.bob_thread()}));
        assert_eq!(msgs[0]["body"], "hello");
        assert_eq!(msgs[0]["ts_server"], 1005);

        // Duplicate delivery is ignored.
        crate::receive::ingest(&f.core, &f.text(1000, "hello")).await.unwrap();
        assert!(!Fixture::names(&f.take_events()).contains(&"message_new".to_owned()));

        // Reaction by Bob on his own message.
        let reaction = DataMessage {
            timestamp: Some(2000),
            reaction: Some(data_message::Reaction {
                emoji: Some("👍".into()),
                remove: Some(false),
                target_author_aci: Some(f.bob.to_string()),
                target_author_aci_binary: None,
                target_sent_timestamp: Some(1000),
            }),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, 2000, reaction.into())).await.unwrap();
        let ev = f.take_events();
        assert_eq!(ev[0]["ev"], "message_updated");
        assert_eq!(ev[0]["message"]["reactions"][0]["emoji"], "👍");

        // Edit.
        let edit = EditMessage {
            target_sent_timestamp: Some(1000),
            data_message: Some(DataMessage { body: Some("hello!".into()), timestamp: Some(3000), ..Default::default() }),
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, 3000, ContentBody::EditMessage(edit))).await.unwrap();
        let ev = f.take_events();
        assert_eq!(ev[0]["message"]["body"], "hello!");
        assert_eq!(ev[0]["message"]["edited"], true);

        // Remote delete.
        let del = DataMessage {
            timestamp: Some(4000),
            delete: Some(data_message::Delete { target_sent_timestamp: Some(1000) }),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, 4000, del.into())).await.unwrap();
        let ev = f.take_events();
        assert_eq!(ev[0]["message"]["deleted"], true);
        assert!(ev.iter().any(|e| e["ev"] == "unread_total" && e["count"] == 0));
    });
}

#[test]
fn read_sync_clears_notifications_and_receipts_update_status() {
    run(async {
        let f = Fixture::new().await;
        crate::receive::ingest(&f.core, &f.text(1000, "one")).await.unwrap();
        crate::receive::ingest(&f.core, &f.text(2000, "two")).await.unwrap();
        f.take_events();
        let sync = SyncMessage {
            read: vec![sync_message::Read {
                sender_aci: Some(f.bob.to_string()),
                timestamp: Some(2000),
                sender_aci_binary: None,
            }],
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.me, 3000, sync.into())).await.unwrap();
        let ev = f.take_events();
        assert!(ev.iter().any(|e| e["ev"] == "notify_clear" && e["thread"] == f.bob_thread()));
        assert!(ev.iter().any(|e| e["ev"] == "unread_total" && e["count"] == 0));

        // Our message, then a read receipt from Bob.
        let r = crate::send::send(&f.core, &json!({"thread": f.bob_thread(), "body": "hi"})).await.unwrap();
        let ts = r["ts"].as_u64().unwrap();
        let receipt = ReceiptMessage { r#type: Some(receipt_message::Type::Read.into()), timestamp: vec![ts] };
        f.take_events();
        crate::receive::ingest(&f.core, &f.content(f.bob, ts + 10, receipt.into())).await.unwrap();
        let ev = f.take_events();
        assert_eq!(ev[0]["message"]["status"], "read");
    });
}

#[test]
fn sent_on_other_device_and_muted_threads() {
    run(async {
        let f = Fixture::new().await;
        let sent = SyncMessage {
            content: Some(sync_message::Content::Sent(sync_message::Sent {
                destination_service_id: Some(f.bob.to_string()),
                timestamp: Some(5000),
                message: Some(DataMessage { body: Some("from phone".into()), timestamp: Some(5000), ..Default::default() }),
                ..Default::default()
            })),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.me, 5000, sent.into())).await.unwrap();
        let ev = f.take_events();
        let m = ev.iter().find(|e| e["ev"] == "message_new").unwrap();
        assert_eq!(m["message"]["outgoing"], true);
        assert_eq!(m["message"]["thread"], f.bob_thread());
        assert!(!Fixture::names(&ev).contains(&"notify".to_owned()));

        crate::send::thread_mute(&f.core, &json!({"thread": f.bob_thread(), "until": -1})).unwrap();
        crate::receive::ingest(&f.core, &f.text(6000, "quiet")).await.unwrap();
        let ev = f.take_events();
        assert!(!Fixture::names(&ev).contains(&"notify".to_owned()));
        assert!(ev.iter().any(|e| e["ev"] == "unread_total" && e["count"] == 0));
    });
}

#[test]
fn offline_commands_queue_and_apply_locally() {
    run(async {
        let f = Fixture::new().await;
        crate::receive::ingest(&f.core, &f.text(1000, "question?")).await.unwrap();
        f.take_events();

        let r = crate::send::send(
            &f.core,
            &json!({"thread": f.bob_thread(), "body": "answer", "quote": {"author": f.bob.to_string(), "ts": 1000}, "local_id": "x1"}),
        )
        .await
        .unwrap();
        let id = r["message_id"].as_i64().unwrap();
        let ts = r["ts"].as_i64().unwrap();
        let ev = f.take_events();
        assert_eq!(ev[0]["ev"], "message_new");
        assert_eq!(ev[0]["message"]["status"], "pending");
        assert_eq!(ev[0]["message"]["quote"]["body"], "question?");

        crate::send::react(&f.core, &json!({"thread": f.bob_thread(), "target_author": f.bob.to_string(), "target_ts": 1000, "emoji": "❤️"}))
            .await
            .unwrap();
        crate::send::edit(&f.core, &json!({"thread": f.bob_thread(), "target_ts": ts, "body": "answer!"})).await.unwrap();
        crate::send::mark_read(&f.core, &json!({"thread": f.bob_thread(), "up_to_ts": 1000})).await.unwrap();
        crate::send::set_draft(&f.core, &json!({"thread": f.bob_thread(), "text": "draft"})).unwrap();

        let kinds: Vec<String> = f.core.db.borrow().outbox_items().unwrap().into_iter().map(|i| i.kind).collect();
        assert_eq!(kinds, vec!["message", "reaction", "edit", "read"]);
        let m = f.query(json!({"q": "message", "id": id}));
        assert_eq!(m["body"], "answer!");
        let t = f.query(json!({"q": "thread", "thread": f.bob_thread()}));
        assert_eq!(t["draft"], "draft");
        assert_eq!(t["unread"], 0);

        // Delete for everyone only for own messages; delete for me removes locally.
        assert!(crate::send::delete(&f.core, &json!({"thread": f.bob_thread(), "target_author": f.bob.to_string(), "target_ts": 1000, "scope": "everyone"}))
            .await
            .is_err());
        crate::send::delete(&f.core, &json!({"thread": f.bob_thread(), "target_author": f.me.to_string(), "target_ts": ts, "scope": "everyone"}))
            .await
            .unwrap();
        assert_eq!(f.query(json!({"q": "message", "id": id}))["deleted"], true);
        f.take_events();
        crate::send::delete(&f.core, &json!({"thread": f.bob_thread(), "target_author": f.bob.to_string(), "target_ts": 1000, "scope": "me"}))
            .await
            .unwrap();
        assert!(f.take_events().iter().any(|e| e["ev"] == "message_removed"));

        crate::send::thread_delete(&f.core, &json!({"thread": f.bob_thread()})).unwrap();
        assert_eq!(f.query(json!({"q": "threads"})).as_array().unwrap().len(), 0);
        // What was queued for the chat went with it; the other devices still learn about both deletions.
        let items = f.core.db.borrow().outbox_items().unwrap();
        assert_eq!(items.iter().map(|i| i.kind.as_str()).collect::<Vec<_>>(), vec!["sync", "sync"]);
    });
}

#[test]
fn sending_clears_the_draft() {
    run(async {
        let f = Fixture::new().await;
        crate::receive::ingest(&f.core, &f.text(1000, "hi")).await.unwrap();
        crate::send::set_draft(&f.core, &json!({"thread": f.bob_thread(), "text": "half"})).unwrap();
        assert_eq!(f.query(json!({"q": "thread", "thread": f.bob_thread()}))["draft"], "half");
        crate::send::send(&f.core, &json!({"thread": f.bob_thread(), "body": "full"})).await.unwrap();
        let t = f.query(json!({"q": "thread", "thread": f.bob_thread()}));
        assert_eq!(t["draft"], "");
        assert_eq!(t["last_snippet"], "full");
    });
}

#[test]
fn another_account_never_sees_the_old_timeline() {
    run(async {
        let f = Fixture::new().await;
        crate::receive::ingest(&f.core, &f.text(1000, "old")).await.unwrap();
        // The timeline was written by a different account.
        f.core.db.borrow_mut().set_self_aci(&Uuid::new_v4().to_string()).unwrap();
        crate::account::activate(&f.core, f.core.net().unwrap()).await;
        assert_eq!(f.core.db.borrow().self_aci(), f.me.to_string());
        let threads = f.query(json!({"q": "threads"}));
        assert!(threads.as_array().unwrap().iter().all(|t| t["id"] != f.bob_thread()));
        // Activating the same account again keeps its history.
        crate::receive::ingest(&f.core, &f.text(2000, "new")).await.unwrap();
        crate::account::activate(&f.core, f.core.net().unwrap()).await;
        assert_eq!(f.query(json!({"q": "messages", "thread": f.bob_thread()}))[0]["body"], "new");
    });
}

#[test]
fn blocked_groups_are_silent() {
    run(async {
        let f = Fixture::new().await;
        let mk = [7u8; 32];
        let thread = crate::ids::group_thread(&mk);
        {
            let db = f.core.db.borrow();
            db.ensure_thread(&thread, "group", "G").unwrap();
            db.set_thread_field(&thread, crate::timeline::ThreadField::Blocked, 1i64.into()).unwrap();
        }
        let dm = DataMessage {
            body: Some("spam".into()),
            timestamp: Some(1000),
            group_v2: Some(presage::libsignal_service::proto::GroupContextV2 {
                master_key: Some(mk.to_vec()),
                revision: Some(1),
                group_change: None,
            }),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, 1000, dm.into())).await.unwrap();
        let ev = f.take_events();
        assert!(!Fixture::names(&ev).iter().any(|n| n == "message_new" || n == "notify"), "{ev:?}");
        assert_eq!(f.query(json!({"q": "messages", "thread": thread})), json!([]));
    });
}

#[test]
fn privacy_options() {
    run(async {
        let f = Fixture::new().await;
        assert_eq!(
            f.query(json!({"q": "options"})),
            json!({"read_receipts": true, "typing_indicators": true, "link_previews": false, "auto_download_max_bytes": 2097152,
                   "calls_relay": false, "calls_when_muted": false})
        );
        crate::options::apply(&f.core);
        assert!(!presage::model::previews::link_previews_enabled());

        assert!(crate::options::set_options(&f.core, &json!({"read_receipts": "no"})).await.is_err());
        let o = crate::options::set_options(&f.core, &json!({"read_receipts": false, "typing_indicators": false}))
            .await
            .unwrap();
        assert_eq!(
            o,
            json!({"read_receipts": false, "typing_indicators": false, "link_previews": false, "auto_download_max_bytes": 2097152,
                   "calls_relay": false, "calls_when_muted": false})
        );
        let o = crate::options::set_options(&f.core, &json!({"auto_download_max_bytes": 0})).await.unwrap();
        assert_eq!(o["auto_download_max_bytes"], 0);
        assert!(crate::options::set_options(&f.core, &json!({"auto_download_max_bytes": -1})).await.is_err());
        assert!(f.take_events().iter().any(|e| e["ev"] == "options" && e["read_receipts"] == false));
        assert_eq!(f.query(json!({"q": "options"}))["typing_indicators"], false);

        // Reading still syncs to our devices, but sends no receipt to the author.
        crate::receive::ingest(&f.core, &f.text(1000, "hi")).await.unwrap();
        crate::send::mark_read(&f.core, &json!({"thread": f.bob_thread(), "up_to_ts": 1000})).await.unwrap();
        let read = f.core.db.borrow().outbox_items().unwrap().into_iter().find(|i| i.kind == "read").unwrap();
        assert_eq!(read.payload["receipts"], false);

        // Read receipts and typing of others are not shown either; delivery receipts are.
        let r = crate::send::send(&f.core, &json!({"thread": f.bob_thread(), "body": "out"})).await.unwrap();
        let ts = r["ts"].as_u64().unwrap();
        f.take_events();
        let receipt = |t: receipt_message::Type| ReceiptMessage { r#type: Some(t.into()), timestamp: vec![ts] };
        crate::receive::ingest(&f.core, &f.content(f.bob, ts + 1, receipt(receipt_message::Type::Read).into())).await.unwrap();
        assert!(f.take_events().is_empty());
        crate::receive::ingest(&f.core, &f.content(f.bob, ts + 2, receipt(receipt_message::Type::Delivery).into()))
            .await
            .unwrap();
        assert_eq!(f.take_events()[0]["message"]["status"], "delivered");
        let typing = presage::libsignal_service::proto::TypingMessage {
            timestamp: Some(ts + 3),
            action: Some(presage::libsignal_service::proto::typing_message::Action::Started.into()),
            group_id: None,
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, ts + 3, typing.into())).await.unwrap();
        assert!(f.take_events().is_empty());

        // The primary device changes the options.
        let sync = SyncMessage {
            content: Some(sync_message::Content::Configuration(sync_message::Configuration {
                read_receipts: Some(true),
                unidentified_delivery_indicators: None,
                typing_indicators: None,
                link_previews: Some(true),
            })),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.me, ts + 4, sync.into())).await.unwrap();
        assert_eq!(
            f.query(json!({"q": "options"})),
            json!({"read_receipts": true, "typing_indicators": false, "link_previews": true, "auto_download_max_bytes": 0,
                   "calls_relay": false, "calls_when_muted": false})
        );
        assert!(presage::model::previews::link_previews_enabled());
        crate::options::set_options(&f.core, &json!({"link_previews": false})).await.unwrap();
        assert!(!presage::model::previews::link_previews_enabled());
    });
}

#[test]
fn send_failures_are_classified() {
    use crate::send::{classify, Failure};
    use presage::libsignal_service::prelude::MessageSenderError;
    use presage::libsignal_service::push_service::ServiceError;
    type PErr = presage::Error<presage_store_sqlite::SqliteStoreError>;
    let proof = MessageSenderError::ProofRequired { token: "t1".into(), options: vec!["captcha".into()] };
    let e = anyhow::Error::new(PErr::MessageSenderError(Box::new(proof))).context("sending");
    assert_eq!(classify(&e), Failure::Proof { token: "t1".into(), options: vec!["captcha".into()] });
    let io = ServiceError::IO(std::io::Error::other("reset"));
    assert_eq!(classify(&anyhow::Error::new(PErr::ServiceError(io))), Failure::Network);
    let ws = MessageSenderError::ServiceError(ServiceError::WsClosing { reason: "gone" });
    assert_eq!(classify(&anyhow::Error::new(PErr::MessageSenderError(Box::new(ws)))), Failure::Network);
    let nf = MessageSenderError::ServiceError(ServiceError::UnregisteredRecipient);
    assert_eq!(classify(&anyhow::Error::new(PErr::MessageSenderError(Box::new(nf)))), Failure::Permanent);
    assert_eq!(classify(&anyhow::Error::new(std::io::Error::other("no file"))), Failure::Permanent);
    assert_eq!(classify(&anyhow::anyhow!("permanent: unknown group")), Failure::Permanent);
    assert_eq!(classify(&anyhow::anyhow!("something")), Failure::Other);
}

#[test]
fn captcha_challenge_pauses_the_queue() {
    run(async {
        let f = Fixture::new().await;
        let r = crate::send::send(&f.core, &json!({"thread": f.bob_thread(), "body": "hi"})).await.unwrap();
        let id = r["message_id"].as_i64().unwrap();
        let item = f.core.db.borrow().outbox_items().unwrap().remove(0);
        f.take_events();
        type PErr = presage::Error<presage_store_sqlite::SqliteStoreError>;
        let proof = presage::libsignal_service::prelude::MessageSenderError::ProofRequired {
            token: "tok".into(),
            options: vec!["captcha".into(), "pushChallenge".into()],
        };
        let e = anyhow::Error::new(PErr::MessageSenderError(Box::new(proof)));
        assert!(!crate::send::on_send_error(&f.core, &item, &e));
        let ev = f.take_events();
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0], json!({"ev": "captcha_required", "scope": "send", "token": "tok", "options": ["captcha", "pushChallenge"]}));
        assert_eq!(f.core.proof_required.borrow().as_deref(), Some("tok"));
        // The message waits instead of failing; the item is not charged an attempt.
        assert_eq!(f.query(json!({"q": "message", "id": id}))["status"], "pending");
        assert_eq!(f.core.db.borrow().outbox_items().unwrap()[0].attempts, 0);
        // A flush does nothing while the challenge is open.
        f.core.online.set(true);
        crate::send::flush_outbox(&f.core).await;
        f.core.online.set(false);
        assert_eq!(f.core.db.borrow().outbox_len().unwrap(), 1);
        assert!(!f.core.flushing.get());
        assert!(crate::send::submit_captcha(&f.core, &json!({"captcha": ""})).await.is_err());

        // Without the captcha option the message fails as before.
        f.core.proof_required.borrow_mut().take();
        let proof = presage::libsignal_service::prelude::MessageSenderError::ProofRequired {
            token: "tok".into(),
            options: vec!["pushChallenge".into()],
        };
        let e = anyhow::Error::new(PErr::MessageSenderError(Box::new(proof)));
        f.take_events();
        assert_eq!(f.query(json!({"q": "thread", "thread": f.bob_thread()}))["last_status"], "pending");
        assert!(crate::send::on_send_error(&f.core, &item, &e));
        assert_eq!(f.query(json!({"q": "message", "id": id}))["status"], "failed");
        // The chat list learns that its newest message failed.
        assert_eq!(f.query(json!({"q": "thread", "thread": f.bob_thread()}))["last_status"], "failed");
        assert!(f.take_events().iter().any(|e| e["ev"] == "thread_updated" && e["thread"]["last_status"] == "failed"));
        // An incoming message after it has no status of ours.
        let dm = DataMessage { timestamp: Some(crate::timeline::now_ms() as u64 + 5000), body: Some("hm?".into()), ..Default::default() };
        crate::receive::ingest(&f.core, &f.content(f.bob, crate::timeline::now_ms() as u64 + 5000, dm.into())).await.unwrap();
        assert_eq!(f.query(json!({"q": "thread", "thread": f.bob_thread()}))["last_status"], "");
    });
}

#[test]
fn cancelled_flush_does_not_block_the_queue() {
    run(async {
        let f = Fixture::new().await;
        // What a flush that is dropped mid-send (timeout of disconnect/drain, aborted task) leaves behind.
        {
            f.core.flushing.set(true);
            let _guard = crate::send::FlushGuard(&f.core);
        }
        assert!(!f.core.flushing.get(), "a dropped flush must release the flag");
    });
}

#[test]
fn damaged_protocol_store_fails_the_start() {
    struct Nop;
    impl EventSink for Nop {
        fn deliver(&self, _json: &str) {}
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("presage.db"), vec![0x42u8; 32 * 1024]).unwrap();
    let r = crate::core::start(Config::new(dir.path(), "0123"), Box::new(Nop));
    let e = r.err().expect("damaged store").to_string();
    assert!(e.starts_with("wrong_key:") || e.starts_with("db_corrupt:"), "{e}");
    // Started once and stopped for good (debug builds derive the key slowly, one shutdown may time out).
    let started = |dir: &std::path::Path| {
        let core = crate::core::start(Config::new(dir, "right"), Box::new(Nop)).unwrap();
        while !core.shutdown() {}
    };
    // An encrypted store opened with the wrong key as well.
    let dir = tempfile::tempdir().unwrap();
    started(dir.path());
    std::fs::remove_file(dir.path().join("sigmo.db")).unwrap();
    let e = crate::core::start(Config::new(dir.path(), "wrong"), Box::new(Nop)).err().expect("wrong key").to_string();
    assert!(e.starts_with("wrong_key:"), "{e}");
    // The timeline with a wrong key.
    let dir = tempfile::tempdir().unwrap();
    started(dir.path());
    let e = crate::core::start(Config::new(dir.path(), "wrong"), Box::new(Nop)).err().expect("wrong key").to_string();
    assert!(e.starts_with("wrong_key:"), "{e}");
}

#[test]
fn pruning_presage_messages_keeps_the_account() {
    run(async {
        let f = Fixture::new().await;
        crate::presage_ext::prune_message_store(&f.core).await;
        use presage::store::StateStore;
        assert!(f.core.store.is_registered().await);
    });
}

fn expire_update(ts: u64, seconds: u32, version: Option<u32>) -> DataMessage {
    DataMessage {
        flags: Some(data_message::Flags::ExpirationTimerUpdate as u32),
        expire_timer: Some(seconds),
        expire_timer_version: version,
        timestamp: Some(ts),
        ..Default::default()
    }
}

fn system_bodies(f: &Fixture, thread: &str) -> Vec<(String, bool, String)> {
    f.query(json!({"q": "messages", "thread": thread}))
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["kind"] == "system")
        .map(|m| {
            (
                m["body"].as_str().unwrap().to_owned(),
                m["outgoing"].as_bool().unwrap(),
                m["author"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn own_expiry_change_is_queued_and_shown() {
    run(async {
        let f = Fixture::new().await;
        crate::receive::ingest(&f.core, &f.text(1000, "hi")).await.unwrap();
        f.take_events();
        let r = crate::send::thread_set_expiry(&f.core, &json!({"thread": f.bob_thread(), "seconds": 3600}))
            .await
            .unwrap();
        assert_eq!(r, json!({"thread": f.bob_thread(), "seconds": 3600}));
        let ev = f.take_events();
        let m = &ev.iter().find(|e| e["ev"] == "message_new").unwrap()["message"];
        assert_eq!(m["kind"], "system");
        assert_eq!(m["body"], "expire_timer:3600");
        assert_eq!(m["outgoing"], true);
        assert_eq!(m["author"], f.me.to_string());
        assert_eq!(m["status"], "pending");
        let t = ev.iter().rev().find(|e| e["ev"] == "thread_updated").unwrap();
        assert_eq!(t["thread"]["expire_timer"], 3600);
        assert_eq!(t["thread"]["unread"], 1, "a system entry is not unread");

        let items = f.core.db.borrow().outbox_items().unwrap();
        let item = items.iter().find(|i| i.kind == "expire_timer").unwrap();
        assert_eq!(item.payload["seconds"], 3600);
        assert_eq!(item.payload["version"], 2);
        assert_eq!(item.message_id, m["id"].as_i64());

        // Later messages carry timer and version.
        let dm = crate::send::data_message_base(&f.core, &f.bob_thread(), 5).unwrap();
        assert_eq!((dm.expire_timer, dm.expire_timer_version), (Some(3600), Some(2)));
        let r = crate::send::send(&f.core, &json!({"thread": f.bob_thread(), "body": "secret"})).await.unwrap();
        assert_eq!(f.query(json!({"q": "message", "id": r["message_id"]}))["expires_in"], 3600);
        crate::send::thread_set_expiry(&f.core, &json!({"thread": f.bob_thread(), "seconds": 0})).await.unwrap();
        let dm = crate::send::data_message_base(&f.core, &f.bob_thread(), 6).unwrap();
        assert_eq!((dm.expire_timer, dm.expire_timer_version), (None, Some(3)));

        assert!(crate::send::thread_set_expiry(&f.core, &json!({"thread": f.bob_thread(), "seconds": -1})).await.is_err());
        assert!(crate::send::thread_set_expiry(&f.core, &json!({"thread": f.bob_thread()})).await.is_err());
        // Groups change the group state on the server; an unknown group fails before that.
        let g = crate::ids::group_thread(&[9u8; 32]);
        let e = crate::send::thread_set_expiry(&f.core, &json!({"thread": g, "seconds": 60})).await.unwrap_err();
        assert!(e.to_string().starts_with("unknown group"), "{e}");
    });
}

#[test]
fn incoming_expiry_changes() {
    run(async {
        let f = Fixture::new().await;
        let th = f.bob_thread();
        // Explicit update from Bob.
        let c = f.content(f.bob, 1000, expire_update(1000, 600, Some(2)).into());
        crate::receive::ingest(&f.core, &c).await.unwrap();
        assert_eq!(f.query(json!({"q": "thread", "thread": th}))["expire_timer"], 600);
        assert_eq!(system_bodies(&f, &th), vec![("expire_timer:600".into(), false, f.bob.to_string())]);
        let ev = f.take_events();
        assert!(!Fixture::names(&ev).contains(&"notify".to_owned()));

        // A stale update (older version) changes nothing.
        let c = f.content(f.bob, 2000, expire_update(2000, 60, Some(1)).into());
        crate::receive::ingest(&f.core, &c).await.unwrap();
        assert_eq!(f.query(json!({"q": "thread", "thread": th}))["expire_timer"], 600);
        assert_eq!(system_bodies(&f, &th).len(), 1);

        // An ordinary message with a newer timer: the change shows up before it.
        let dm = DataMessage {
            body: Some("now a day".into()),
            expire_timer: Some(86400),
            expire_timer_version: Some(3),
            timestamp: Some(3000),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, 3000, dm.into())).await.unwrap();
        assert_eq!(f.query(json!({"q": "thread", "thread": th}))["expire_timer"], 86400);
        let msgs = f.query(json!({"q": "messages", "thread": th}));
        let n = msgs.as_array().unwrap().len();
        assert_eq!(msgs[n - 2]["body"], "expire_timer:86400");
        assert_eq!(msgs[n - 1]["body"], "now a day");
        assert_eq!(msgs[n - 1]["expires_in"], 86400);

        // Our own change on another device: outgoing, authored by us.
        let sent = SyncMessage {
            content: Some(sync_message::Content::Sent(sync_message::Sent {
                destination_service_id: Some(f.bob.to_string()),
                timestamp: Some(4000),
                message: Some(expire_update(4000, 0, Some(4))),
                ..Default::default()
            })),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.me, 4000, sent.into())).await.unwrap();
        assert_eq!(f.query(json!({"q": "thread", "thread": th}))["expire_timer"], 0);
        assert_eq!(system_bodies(&f, &th).last().unwrap(), &("expire_timer:0".into(), true, f.me.to_string()));
    });
}

#[test]
fn group_timer_changes_come_from_the_group_state() {
    use presage::libsignal_service::groups_v2::{Role, Timer};
    use presage::model::groups::{Group, Member};
    use presage::store::ContentsStore;
    run(async {
        let f = Fixture::new().await;
        let mk = [5u8; 32];
        let thread = crate::ids::group_thread(&mk);
        let member = |u: Uuid| Member {
            aci: Aci::from(u),
            role: Role::Default,
            profile_key: ProfileKey::create([2u8; 32]),
            joined_at_revision: 0,
            label: None,
            label_emoji: None,
        };
        let group = |revision: u32, timer: Option<u32>| Group {
            title: "G".into(),
            avatar: String::new(),
            disappearing_messages_timer: timer.map(|duration| Timer { duration }),
            access_control: None,
            revision,
            members: vec![member(f.me), member(f.bob)],
            pending_members: vec![],
            requesting_members: vec![],
            invite_link_password: vec![],
            description: None,
        };
        let store = f.core.store.clone();
        store.save_group(mk, group(1, None)).await.unwrap();
        crate::groups::refresh_from_store(&f.core, &mk).await;
        assert_eq!(f.query(json!({"q": "thread", "thread": thread}))["expire_timer"], 0);

        let change = |rev: u32, ts: u64| DataMessage {
            timestamp: Some(ts),
            group_v2: Some(presage::libsignal_service::proto::GroupContextV2 {
                master_key: Some(mk.to_vec()),
                revision: Some(rev),
                group_change: Some(vec![1, 2, 3]),
            }),
            ..Default::default()
        };
        // Bob sets a timer: the change is fetched into the store (here: put there), the entry names the timer.
        store.save_group(mk, group(2, Some(3600))).await.unwrap();
        crate::receive::ingest(&f.core, &f.content(f.bob, 1000, change(2, 1000).into())).await.unwrap();
        assert_eq!(f.query(json!({"q": "thread", "thread": thread}))["expire_timer"], 3600);
        assert_eq!(system_bodies(&f, &thread), vec![("expire_timer:3600".into(), false, f.bob.to_string())]);

        // Another change (title) stays `group_update`; we switched the timer off on another device.
        store.save_group(mk, Group { title: "H".into(), ..group(3, Some(3600)) }).await.unwrap();
        crate::receive::ingest(&f.core, &f.content(f.bob, 2000, change(3, 2000).into())).await.unwrap();
        store.save_group(mk, group(4, None)).await.unwrap();
        let sent = SyncMessage {
            content: Some(sync_message::Content::Sent(sync_message::Sent {
                timestamp: Some(3000),
                message: Some(change(4, 3000)),
                ..Default::default()
            })),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.me, 3000, sent.into())).await.unwrap();
        assert_eq!(f.query(json!({"q": "thread", "thread": thread}))["expire_timer"], 0);
        let entries = system_bodies(&f, &thread);
        assert_eq!(entries[1], ("group_update".into(), false, f.bob.to_string()));
        assert_eq!(entries[2], ("expire_timer:0".into(), true, f.me.to_string()));

        // A group the storage service brought (no message yet) reaches the loaded chat list.
        let other = [6u8; 32];
        store.save_group(other, group(1, None)).await.unwrap();
        f.take_events();
        crate::groups::sync_all_from_store(&f.core).await;
        let ev = f.take_events();
        let other = crate::ids::group_thread(&other);
        assert!(ev.iter().any(|e| e["ev"] == "thread_updated" && e["thread"]["id"] == other), "{ev:?}");
    });
}

#[test]
fn voice_notes() {
    use presage::libsignal_service::proto::AttachmentPointer;
    run(async {
        let f = Fixture::new().await;
        let pointer = |flags: Option<u32>| AttachmentPointer {
            content_type: Some("audio/aac".into()),
            size: Some(100),
            flags,
            ..Default::default()
        };
        let dm = DataMessage {
            attachments: vec![pointer(Some(1)), pointer(Some(2)), pointer(None)],
            timestamp: Some(1000),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, 1000, dm.into())).await.unwrap();
        let m = &f.query(json!({"q": "messages", "thread": f.bob_thread()}))[0];
        let voice: Vec<bool> = m["attachments"].as_array().unwrap().iter().map(|a| a["voice_note"].as_bool().unwrap()).collect();
        assert_eq!(voice, vec![true, false, false]);
        assert!(m["attachments"][0].get("duration_ms").is_none(), "unknown until downloaded");

        // Sending: a path, or {path, voice_note}; the playing time comes from the file.
        let dir = tempfile::tempdir().unwrap();
        let rec = dir.path().join("rec.aac");
        let mut adts = Vec::new();
        for _ in 0..47 {
            // 47 frames of 1024 samples at 48 kHz = 1002 ms.
            let len = 9usize;
            adts.extend([0xff, 0xf1, (1 << 6) | (3 << 2), 0x80, (len >> 3) as u8, (((len & 7) << 5) | 0x1f) as u8, 0xfc, 0, 0]);
        }
        std::fs::write(&rec, adts).unwrap();
        let doc = dir.path().join("notes.txt");
        std::fs::write(&doc, "x").unwrap();
        let r = crate::send::send(
            &f.core,
            &json!({"thread": f.bob_thread(), "attachments": [
                {"path": rec.display().to_string(), "voice_note": true}, doc.display().to_string()]}),
        )
        .await
        .unwrap();
        let m = f.query(json!({"q": "message", "id": r["message_id"]}));
        assert_eq!(m["attachments"][0]["voice_note"], true);
        assert_eq!(m["attachments"][0]["duration_ms"], 1002);
        assert_eq!(m["attachments"][1]["voice_note"], false);
        assert!(m["attachments"][1].get("duration_ms").is_none());
        let item = f.core.db.borrow().outbox_items().unwrap().into_iter().find(|i| i.kind == "message").unwrap();
        let files = crate::send::outgoing_files(&item.payload["attachments"]);
        assert_eq!(files.iter().map(|f| f.voice_note).collect::<Vec<_>>(), vec![true, false]);
        // Queue entries written before voice notes existed (plain paths) still work.
        assert_eq!(crate::send::outgoing_files(&json!(["/a", {"path": "/b"}, 3, {"voice_note": true}])).len(), 2);
    });
}

#[test]
fn shutdown_ends_the_core_and_its_events() {
    let dir = tempfile::tempdir().unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    // A raw key as the application uses: a passphrase runs the key derivation for every connection, which in
    // debug builds can keep the core in its start-up longer than shutdown waits.
    let key = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    let core = crate::core::start(Config::new(dir.path(), key), Box::new(Collect(events.clone()))).unwrap();
    // One core per data directory.
    let err = crate::core::start(Config::new(dir.path(), key), Box::new(Collect(events.clone()))).err().unwrap();
    assert!(err.to_string().starts_with("core_running"), "{err}");
    assert!(core.shutdown());
    assert!(core.shutdown(), "a second call reports the ended thread again");
    let before = events.lock().unwrap().len();
    core.command(r#"{"cmd":"set_draft","thread":"n:self","text":"x"}"#);
    core.command("not json");
    assert_eq!(events.lock().unwrap().len(), before, "no events after shutdown");
    // The directory is free again.
    let again = crate::core::start(Config::new(dir.path(), key), Box::new(Collect(events.clone()))).unwrap();
    assert!(again.shutdown());
}

#[test]
fn contact_sync_and_sync_state() {
    run(async {
        let f = Fixture::new().await;
        f.core.db.borrow().kv_set("primary", "0").unwrap();
        // After linking: requests to the primary device go through the outbox, nothing waits for the network.
        crate::sync::after_linking(&f.core);
        let kinds: Vec<String> = f.core.db.borrow().outbox_items().unwrap().into_iter().map(|i| i.payload["what"].to_string()).collect();
        assert_eq!(kinds, vec!["\"contacts\"", "\"blocked\"", "\"config\""]);
        let state = f.query(json!({"q": "sync_state"}));
        assert_eq!(state["contacts"]["state"], "requested");
        assert_eq!(state["history"], "unsupported");
        assert!(f.take_events().iter().any(|e| e["ev"] == "sync" && e["what"] == "contacts" && e["state"] == "requested"));

        // A sync that could not be downloaded is a failure and is requested again on the next queue_empty.
        crate::sync::contacts_received(&f.core, true, None).await;
        assert_eq!(f.query(json!({"q": "sync_state"}))["contacts"]["state"], "failed");
        f.core.db.borrow().conn().execute("DELETE FROM outbox", []).unwrap();
        f.core.storage_running.set(true); // no storage service here
        crate::sync::on_queue_empty(&f.core);
        let items = f.core.db.borrow().outbox_items().unwrap();
        assert_eq!(items.len(), 1, "only the failed contacts sync is repeated: {items:?}");
        assert_eq!(items[0].kind, "sync_request");

        // The contacts arrive: names and numbers, an event to reload the list, and the phase is done.
        let carol = Uuid::new_v4();
        let contacts = vec![
            presage::model::contacts::Contact {
                uuid: carol,
                phone_number: Some(PhoneNumber::from_str("+4915100000003").unwrap()),
                name: "Carol".into(),
                verified: Default::default(),
                profile_key: vec![],
                expire_timer: 0,
                expire_timer_version: 1,
                inbox_position: 0,
                avatar: None,
            },
            presage::model::contacts::Contact {
                uuid: f.me,
                phone_number: None,
                name: "Me".into(),
                verified: Default::default(),
                profile_key: vec![],
                expire_timer: 0,
                expire_timer_version: 1,
                inbox_position: 0,
                avatar: None,
            },
        ];
        f.take_events();
        crate::sync::contacts_received(&f.core, true, Some(contacts)).await;
        let list = f.query(json!({"q": "contacts"}));
        assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
        assert_eq!(list[0]["name"], "Carol");
        assert_eq!(list[0]["number"], "+4915100000003");
        let ev = f.take_events();
        assert!(ev.iter().any(|e| e["ev"] == "contacts_changed"), "{ev:?}");
        assert!(ev.iter().any(|e| e["ev"] == "sync" && e["what"] == "contacts" && e["state"] == "done" && e["count"] == 2));
        // Done: not requested again.
        f.core.db.borrow().conn().execute("DELETE FROM outbox", []).unwrap();
        crate::sync::on_queue_empty(&f.core);
        assert!(f.core.db.borrow().outbox_items().unwrap().is_empty());

        // A primary device never asks.
        f.core.db.borrow().kv_set("primary", "1").unwrap();
        assert!(crate::sync::request(&f.core, "contacts").is_err());
        assert!(crate::sync::request(&f.core, "everything").is_err());
    });
}

#[test]
fn block_list_and_options_sync_through_the_outbox() {
    run(async {
        let f = Fixture::new().await;
        f.core.db.borrow().kv_set("primary", "1").unwrap();
        let r = crate::profile::block(&f.core, &json!({"aci": f.bob.to_string(), "blocked": true})).await.unwrap();
        assert_eq!(r["synced"], true);
        crate::options::set_options(&f.core, &json!({"read_receipts": false})).await.unwrap();
        let items = f.core.db.borrow().outbox_items().unwrap();
        let kinds: Vec<&str> = items.iter().map(|i| i.kind.as_str()).collect();
        assert_eq!(kinds, vec!["sync", "sync"]);
        use presage::libsignal_service::prelude::ProtobufMessage;
        use base64::Engine;
        let decode = |i: &crate::timeline::OutboxItem| {
            let bytes = base64::engine::general_purpose::STANDARD.decode(i.payload["proto"].as_str().unwrap()).unwrap();
            SyncMessage::decode(bytes.as_slice()).unwrap()
        };
        match decode(&items[0]).content {
            Some(sync_message::Content::Blocked(b)) => assert_eq!(b.acis, vec![f.bob.to_string()]),
            other => panic!("{other:?}"),
        }
        assert!(matches!(decode(&items[1]).content, Some(sync_message::Content::Configuration(_))));
    });
}

#[test]
fn identity_change_shows_in_the_chat() {
    run(async {
        let f = Fixture::new().await;
        crate::receive::ingest(&f.core, &f.text(1000, "hi")).await.unwrap();
        let verified = |key: u8| presage::libsignal_service::proto::Verified {
            destination_aci: Some(f.bob.to_string()),
            destination_aci_binary: None,
            identity_key: Some(vec![key; 33]),
            state: Some(0),
            null_message: None,
        };
        let sync = |v| SyncMessage { content: Some(sync_message::Content::Verified(v)), ..Default::default() };
        crate::receive::ingest(&f.core, &f.content(f.me, 2000, sync(verified(1)).into())).await.unwrap();
        crate::receive::ingest(&f.core, &f.content(f.me, 3000, sync(verified(2)).into())).await.unwrap();
        let msgs = f.query(json!({"q": "messages", "thread": f.bob_thread()}));
        let system: Vec<&Value> = msgs.as_array().unwrap().iter().filter(|m| m["kind"] == "system").collect();
        assert_eq!(system.len(), 1, "{msgs}");
        assert_eq!(system[0]["body"], "identity_changed");
        assert!(f.take_events().iter().any(|e| e["ev"] == "identity_changed"));
        // The system entry does not move the chat: time and snippet stay those of the last message.
        let thread = f.query(json!({"q": "thread", "thread": f.bob_thread()}));
        assert_eq!(thread["last_ts"], 1000, "{thread}");
    });
}

// ------------------------------------------------------------------------------- mentions, polls, stories ...

fn mention(aci: Uuid, start: u32) -> presage::libsignal_service::proto::BodyRange {
    use presage::libsignal_service::proto::{body_range, BodyRange};
    BodyRange { start: Some(start), length: Some(1), associated_value: Some(body_range::AssociatedValue::MentionAci(aci.to_string())) }
}

// A muted chat notifies for a mention of the user only (with the author in the event), unless the chat's storage
// service record turns mentions off as well.
#[test]
fn mentions_notify_in_muted_chats() {
    run(async {
        let f = Fixture::new().await;
        crate::receive::ingest(&f.core, &f.text(500, "hallo")).await.unwrap();
        crate::send::thread_mute(&f.core, &json!({"thread": f.bob_thread(), "until": -1})).unwrap();
        f.take_events();
        crate::receive::ingest(&f.core, &f.text(1000, "quiet")).await.unwrap();
        assert!(!Fixture::names(&f.take_events()).contains(&"notify".to_owned()));

        let dm = DataMessage { body: Some("\u{fffc} schau mal".into()), body_ranges: vec![mention(f.me, 0)], timestamp: Some(2000), ..Default::default() };
        crate::receive::ingest(&f.core, &f.content(f.bob, 2000, dm.into())).await.unwrap();
        let ev = f.take_events();
        let notify = ev.iter().find(|e| e["ev"] == "notify").expect("a mention notifies in a muted chat");
        assert_eq!(notify["author"], f.bob.to_string());
        let dm = DataMessage { body: Some("\u{fffc} nicht du".into()), body_ranges: vec![mention(f.bob, 0)], timestamp: Some(3000), ..Default::default() };
        crate::receive::ingest(&f.core, &f.content(f.bob, 3000, dm.into())).await.unwrap();
        assert!(!Fixture::names(&f.take_events()).contains(&"notify".to_owned()));

        // The group setting from the storage service.
        use presage::libsignal_service::prelude::ProtobufMessage;
        use presage::libsignal_service::proto::{storage_record, GroupV2Record, StorageRecord};
        let group = "g:0101";
        assert!(crate::storage::mentions_notify_when_muted(&f.core.db.borrow(), group));
        let record = StorageRecord {
            record: Some(storage_record::Record::GroupV2(GroupV2Record { dont_notify_for_mentions_if_muted: true, ..Default::default() })),
        };
        f.core.db.borrow().conn().execute(
            "INSERT INTO storage_records (raw_id, kind, thread, record) VALUES (x'01', ?1, ?2, ?3)",
            rusqlite::params![crate::storage::records::GROUP_V2, group, record.encode_to_vec()],
        ).unwrap();
        assert!(!crate::storage::mentions_notify_when_muted(&f.core.db.borrow(), group));
    });
}

// The search finds the names that mentions show ("@Name"), which the stored text has as U+FFFC.
#[test]
fn search_finds_mentioned_names() {
    run(async {
        let f = Fixture::new().await;
        let carla = Uuid::new_v4();
        f.core.db.borrow().upsert_contact(&carla.to_string(), "", "Carla Brandt", "", "").unwrap();
        let dm = DataMessage { body: Some("frag \u{fffc} morgen".into()), body_ranges: vec![mention(carla, 5)], timestamp: Some(1000), ..Default::default() };
        crate::receive::ingest(&f.core, &f.content(f.bob, 1000, dm.into())).await.unwrap();
        crate::receive::ingest(&f.core, &f.text(2000, "ohne Erwähnung")).await.unwrap();
        for text in ["Brandt", "@carla", "Ca"] {
            let hits = f.query(json!({"q": "search", "text": text}));
            let bodies: Vec<&str> = hits.as_array().unwrap().iter().map(|m| m["body"].as_str().unwrap()).collect();
            assert_eq!(bodies, ["frag \u{fffc} morgen"], "{text}");
        }
        // The text itself is still found, and other names are not.
        assert_eq!(f.query(json!({"q": "search", "text": "morgen"})).as_array().unwrap().len(), 1);
        assert!(f.query(json!({"q": "search", "text": "Dora"})).as_array().unwrap().is_empty());
    });
}

// An expired story of someone without a chat leaves no empty chat; a chat with a draft stays.
#[test]
fn expired_story_leaves_no_empty_chat() {
    use presage::libsignal_service::proto::{story_message, StoryMessage, TextAttachment};
    run(async {
        let f = Fixture::new().await;
        let posted = (crate::timeline::now_ms() - crate::receive::STORY_MS + 1000) as u64;
        let story = StoryMessage {
            attachment: Some(story_message::Attachment::TextAttachment(TextAttachment { text: Some("Urlaub".into()), ..Default::default() })),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, posted, ContentBody::StoryMessage(story))).await.unwrap();
        assert!(f.core.db.borrow().thread_exists(&f.bob_thread()).unwrap());
        let later = crate::timeline::now_ms() + 2000;
        assert_eq!(f.core.db.borrow().expire_messages(later).unwrap().len(), 1);
        crate::send::set_draft(&f.core, &json!({"thread": f.bob_thread(), "text": "Hallo"})).unwrap();
        assert!(f.core.db.borrow().drop_unused_contact_threads(Some(&f.bob_thread())).unwrap().is_empty());
        crate::send::set_draft(&f.core, &json!({"thread": f.bob_thread(), "text": ""})).unwrap();
        let db = f.core.db.borrow();
        assert_eq!(db.drop_unused_contact_threads(Some(&f.bob_thread())).unwrap(), [f.bob_thread()]);
        assert!(!db.thread_exists(&f.bob_thread()).unwrap());
    });
}

fn messages(f: &Fixture) -> Vec<Value> {
    f.query(json!({"q": "messages", "thread": f.bob_thread()})).as_array().unwrap().clone()
}

#[test]
fn mentions_and_styles_are_kept_and_sent() {
    use presage::libsignal_service::proto::{body_range, BodyRange};
    run(async {
        let f = Fixture::new().await;
        let bold = BodyRange { start: Some(2), length: Some(4), associated_value: Some(body_range::AssociatedValue::Style(body_range::Style::Bold.into())) };
        let dm = DataMessage {
            body: Some("\u{fffc} kommst du?".into()),
            body_ranges: vec![mention(f.me, 0), bold],
            timestamp: Some(1000),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, 1000, dm.into())).await.unwrap();
        let ev = f.take_events();
        let notify = ev.iter().find(|e| e["ev"] == "notify").unwrap();
        assert_eq!(notify["mentions"], json!([{"start": 0, "length": 1, "aci": f.me.to_string()}]));
        let m = &messages(&f)[0];
        assert_eq!(m["body"], "\u{fffc} kommst du?");
        assert_eq!(m["mentions"], json!([{"start": 0, "length": 1, "aci": f.me.to_string()}]));
        assert_eq!(m["styles"], json!([{"start": 2, "length": 4, "style": "bold"}]));
        let t = f.query(json!({"q": "thread", "thread": f.bob_thread()}));
        assert_eq!(t["last_mentions"].as_array().unwrap().len(), 1);
        assert_eq!(t["last_kind"], "");

        // Outgoing: "@Name" spans become U+FFFC with a range; the quote keeps the quoted mentions.
        let body = "Ja, @Bob 👍";
        let sent = crate::send::send(&f.core, &json!({"thread": f.bob_thread(), "body": body,
            "mentions": [{"start": 4, "length": 4, "aci": f.bob.to_string()}], "quote": {"author": f.bob.to_string(), "ts": 1000}}))
            .await
            .unwrap();
        let own = f.query(json!({"q": "message", "id": sent["message_id"]}));
        assert_eq!(own["body"], "Ja, \u{fffc} 👍");
        assert_eq!(own["mentions"], json!([{"start": 4, "length": 1, "aci": f.bob.to_string()}]));
        assert_eq!(own["quote"]["mentions"].as_array().unwrap().len(), 1);
        let items = f.core.db.borrow().outbox_items().unwrap();
        let item = items.iter().find(|i| i.kind == "message").unwrap();
        assert_eq!(item.payload["ranges"][0]["start"], 4);
        assert_eq!(item.payload["quote"]["ranges"][0]["aci"], f.me.to_string());
        assert!(crate::send::send(&f.core, &json!({"thread": f.bob_thread(), "body": "x",
            "mentions": [{"start": 0, "length": 5, "aci": f.bob.to_string()}]})).await.is_err());

        // An edit brings its own ranges.
        let edit = EditMessage {
            target_sent_timestamp: Some(1000),
            data_message: Some(DataMessage { body: Some("kommst du?".into()), timestamp: Some(1500), ..Default::default() }),
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, 1500, ContentBody::EditMessage(edit))).await.unwrap();
        let m = f.query(json!({"q": "messages", "thread": f.bob_thread()}))[0].clone();
        assert_eq!((m["body"].as_str(), m["mentions"].as_array().unwrap().len()), (Some("kommst du?"), 0));
    });
}

#[test]
fn polls_votes_and_their_end() {
    run(async {
        let f = Fixture::new().await;
        let poll = DataMessage {
            timestamp: Some(1000),
            poll_create: Some(data_message::PollCreate {
                question: Some("Pizza?".into()),
                allow_multiple: Some(false),
                options: vec!["ja".into(), "nein".into()],
            }),
            required_protocol_version: Some(8),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, 1000, poll.into())).await.unwrap();
        let m = &messages(&f)[0];
        assert_eq!((m["body"].as_str(), m["poll"]["options"].as_array().unwrap().len()), (Some("Pizza?"), 2));
        assert_eq!(f.query(json!({"q": "thread", "thread": f.bob_thread()}))["last_kind"], "poll");

        let vote = |count: u32, options: Vec<u32>| DataMessage {
            timestamp: Some(2000 + u64::from(count)),
            poll_vote: Some(data_message::PollVote {
                target_author_aci_binary: Some(f.bob.as_bytes().to_vec()),
                target_sent_timestamp: Some(1000),
                option_indexes: options,
                vote_count: Some(count),
            }),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, 2001, vote(1, vec![0]).into())).await.unwrap();
        crate::receive::ingest(&f.core, &f.content(f.bob, 2002, vote(1, vec![1]).into())).await.unwrap(); // same count: stale
        let poll = &messages(&f)[0]["poll"];
        assert_eq!((poll["options"][0]["votes"].as_i64(), poll["voters"].as_i64()), (Some(1), Some(1)));
        crate::receive::ingest(&f.core, &f.content(f.bob, 2003, vote(2, vec![1, 0]).into())).await.unwrap();
        let poll = &messages(&f)[0]["poll"];
        assert_eq!((poll["options"][0]["votes"].as_i64(), poll["options"][1]["votes"].as_i64()), (Some(1), Some(0)), "single choice keeps one");

        crate::send::poll_vote(&f.core, &json!({"thread": f.bob_thread(), "target_author": f.bob.to_string(), "target_ts": 1000, "options": [1]}))
            .await
            .unwrap();
        let poll = &messages(&f)[0]["poll"];
        assert_eq!((poll["options"][1]["mine"].as_bool(), poll["voters"].as_i64()), (Some(true), Some(2)));
        let items = f.core.db.borrow().outbox_items().unwrap();
        assert_eq!(items.iter().find(|i| i.kind == "poll_vote").unwrap().payload["count"], 1);

        // Only its author ends a poll; then votes no longer count.
        let end = || DataMessage {
            timestamp: Some(3000),
            poll_terminate: Some(data_message::PollTerminate { target_sent_timestamp: Some(1000) }),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.me, 3000, end().into())).await.unwrap();
        assert_eq!(messages(&f)[0]["poll"]["ended"], false);
        crate::receive::ingest(&f.core, &f.content(f.bob, 3000, end().into())).await.unwrap();
        let list = messages(&f);
        assert_eq!(list[0]["poll"]["ended"], true);
        assert_eq!((list[1]["kind"].as_str(), list[1]["body"].as_str()), (Some("system"), Some("poll_ended:Pizza?")));
        assert!(crate::send::poll_vote(&f.core, &json!({"thread": f.bob_thread(), "target_author": f.bob.to_string(), "target_ts": 1000, "options": [0]}))
            .await
            .is_err());

        // Our own poll.
        let own = crate::send::poll_create(&f.core, &json!({"thread": f.bob_thread(), "question": "Kino?", "options": ["Fr", "Sa"], "multiple": true}))
            .await
            .unwrap();
        assert_eq!(f.query(json!({"q": "message", "id": own["message_id"]}))["poll"]["multiple"], true);
        crate::send::poll_end(&f.core, &json!({"thread": f.bob_thread(), "target_ts": own["ts"]})).await.unwrap();
        assert_eq!(f.query(json!({"q": "message", "id": own["message_id"]}))["poll"]["ended"], true);
    });
}

#[test]
fn view_once_stories_contacts_and_hints() {
    use presage::libsignal_service::proto::{story_message, text_attachment, AttachmentPointer, StoryMessage, TextAttachment};
    run(async {
        let f = Fixture::new().await;
        let photo = AttachmentPointer { content_type: Some("image/jpeg".into()), size: Some(10), ..Default::default() };
        let once = DataMessage { timestamp: Some(1000), attachments: vec![photo], is_view_once: Some(true), ..Default::default() };
        crate::receive::ingest(&f.core, &f.content(f.bob, 1000, once.into())).await.unwrap();
        let m = messages(&f)[0].clone();
        assert_eq!(m["view_once"], json!({"viewed": false, "mime": "image/jpeg"}));
        assert_eq!(f.query(json!({"q": "thread", "thread": f.bob_thread()}))["last_kind"], "view_once");
        crate::send::view_once_open(&f.core, &json!({"message_id": m["id"]})).await.unwrap();
        let m = messages(&f)[0].clone();
        assert_eq!((m["view_once"]["viewed"].as_bool(), m["attachments"].as_array().unwrap().len()), (Some(true), 0));
        assert!(f.core.db.borrow().outbox_items().unwrap().iter().any(|i| i.kind == "view_once_open"));
        assert_eq!(f.query(json!({"q": "thread", "thread": f.bob_thread()}))["last_snippet"], "image/jpeg");

        // A story: shown, but no unread message, no notification, and not the chat's snippet.
        f.take_events();
        let now = crate::timeline::now_ms() as u64;
        let story = StoryMessage {
            attachment: Some(story_message::Attachment::TextAttachment(TextAttachment {
                text: Some("Urlaub!".into()),
                background: Some(text_attachment::Background::Color(0xff11_2233)),
                ..Default::default()
            })),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, now, ContentBody::StoryMessage(story.clone()))).await.unwrap();
        assert!(!Fixture::names(&f.take_events()).contains(&"notify".to_owned()));
        let s = messages(&f).into_iter().find(|m| m["kind"] == "story").unwrap();
        assert_eq!((s["body"].as_str(), s["story"]["background"].as_str(), s["expires_in"].as_i64()), (Some("Urlaub!"), Some("#112233"), Some(86400)));
        let t = f.query(json!({"q": "thread", "thread": f.bob_thread()}));
        assert_eq!((t["unread"].as_i64(), t["last_snippet"].as_str()), (Some(0), Some("image/jpeg")));
        // Stories older than a day are not shown.
        crate::receive::ingest(&f.core, &f.content(f.bob, 5000, ContentBody::StoryMessage(story))).await.unwrap();
        assert_eq!(messages(&f).iter().filter(|m| m["kind"] == "story").count(), 1);

        // A reaction to a story that is not here: a reply to the story.
        let reaction = DataMessage {
            timestamp: Some(now + 1),
            reaction: Some(data_message::Reaction {
                emoji: Some("🔥".into()),
                target_author_aci: Some(f.me.to_string()),
                target_sent_timestamp: Some(500),
                ..Default::default()
            }),
            story_context: Some(data_message::StoryContext { author_aci: Some(f.me.to_string()), sent_timestamp: Some(500), author_aci_binary: None }),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, now + 1, reaction.into())).await.unwrap();
        let r = messages(&f).into_iter().find(|m| m["story_reply"].is_object()).unwrap();
        assert_eq!(r["story_reply"]["reaction"], "🔥");

        // A contact card.
        let card = DataMessage {
            timestamp: Some(now + 2),
            contact: vec![data_message::Contact {
                name: Some(data_message::contact::Name { given_name: Some("Eva".into()), family_name: Some("Klein".into()), ..Default::default() }),
                number: vec![data_message::contact::Phone { value: Some("+4915100000200".into()), ..Default::default() }],
                ..Default::default()
            }],
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &f.content(f.bob, now + 2, card.into())).await.unwrap();
        let c = messages(&f).into_iter().find(|m| m["contacts"].as_array().is_some_and(|c| !c.is_empty())).unwrap();
        assert_eq!((c["contacts"][0]["name"].as_str(), c["contacts"][0]["numbers"][0].as_str()), (Some("Eva Klein"), Some("+4915100000200")));
        let t = f.query(json!({"q": "thread", "thread": f.bob_thread()}));
        assert_eq!((t["last_kind"].as_str(), t["last_snippet"].as_str()), (Some("contact"), Some("Eva Klein")));

        // What Sigmo cannot show leaves a line; profile key updates leave nothing.
        let payment = DataMessage { timestamp: Some(now + 3), payment: Some(Default::default()), ..Default::default() };
        crate::receive::ingest(&f.core, &f.content(f.bob, now + 3, payment.into())).await.unwrap();
        let newer = DataMessage { timestamp: Some(now + 4), required_protocol_version: Some(99), ..Default::default() };
        crate::receive::ingest(&f.core, &f.content(f.bob, now + 4, newer.into())).await.unwrap();
        let key = DataMessage { timestamp: Some(now + 5), flags: Some(4), profile_key: Some(vec![1; 32]), ..Default::default() };
        crate::receive::ingest(&f.core, &f.content(f.bob, now + 5, key.into())).await.unwrap();
        let system: Vec<String> = messages(&f)
            .iter()
            .filter(|m| m["kind"] == "system")
            .map(|m| m["body"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(system, ["payment", "unsupported"]);
    });
}

#[test]
fn deletions_from_another_device() {
    use presage::libsignal_service::proto::sync_message::{delete_for_me, message_request_response};
    use presage::libsignal_service::proto::{addressable_message, conversation_identifier, AddressableMessage, ConversationIdentifier};
    run(async {
        let f = Fixture::new().await;
        for ts in [1000, 2000, 3000] {
            crate::receive::ingest(&f.core, &f.text(ts, "hi")).await.unwrap();
        }
        let conversation = ConversationIdentifier {
            identifier: Some(conversation_identifier::Identifier::ThreadServiceId(f.bob.to_string())),
        };
        let message = |ts: u64| AddressableMessage {
            author: Some(addressable_message::Author::AuthorServiceIdBinary(f.bob.as_bytes().to_vec())),
            sent_timestamp: Some(ts),
        };
        let sync = |content| f.content(f.me, 5000, ContentBody::SynchronizeMessage(SyncMessage { content: Some(content), ..Default::default() }));
        let count = |f: &Fixture| f.query(json!({"q": "messages", "thread": f.bob_thread()})).as_array().unwrap().len();

        // One message deleted for me on the phone.
        let d = sync_message::DeleteForMe {
            message_deletes: vec![delete_for_me::MessageDeletes { conversation: Some(conversation.clone()), messages: vec![message(1000)] }],
            ..Default::default()
        };
        f.take_events();
        crate::receive::ingest(&f.core, &sync(sync_message::Content::DeleteForMe(d))).await.unwrap();
        assert_eq!(count(&f), 2);
        assert!(f.take_events().iter().any(|e| e["ev"] == "message_removed"));

        // The chat deleted up to the message at 2000: the newer one stays, and so does the chat.
        let d = sync_message::DeleteForMe {
            conversation_deletes: vec![delete_for_me::ConversationDelete {
                conversation: Some(conversation.clone()),
                most_recent_messages: vec![message(2000), message(1500)],
                is_full_delete: Some(true),
                ..Default::default()
            }],
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &sync(sync_message::Content::DeleteForMe(d.clone()))).await.unwrap();
        assert_eq!(count(&f), 1);

        // The same up to the newest: the chat goes.
        let mut d = d;
        d.conversation_deletes[0].most_recent_messages = vec![message(3000)];
        crate::receive::ingest(&f.core, &sync(sync_message::Content::DeleteForMe(d))).await.unwrap();
        assert!(f.query(json!({"q": "thread", "thread": f.bob_thread()})).is_null());
        assert!(f.take_events().iter().any(|e| e["ev"] == "thread_removed"));

        // A message request answered with "block and delete" on the phone.
        crate::receive::ingest(&f.core, &f.text(6000, "spam")).await.unwrap();
        let r = sync_message::MessageRequestResponse {
            thread_aci: Some(f.bob.to_string()),
            r#type: Some(message_request_response::Type::BlockAndDelete.into()),
            ..Default::default()
        };
        crate::receive::ingest(&f.core, &sync(sync_message::Content::MessageRequestResponse(r))).await.unwrap();
        assert!(f.query(json!({"q": "thread", "thread": f.bob_thread()})).is_null());
        assert!(f.core.db.borrow().contact_blocked(&f.bob.to_string()).unwrap());
        // Nothing of this goes back to the other devices.
        assert_eq!(f.core.db.borrow().outbox_len().unwrap(), 0);
    });
}

#[test]
fn deletions_here_go_to_the_other_devices() {
    use presage::libsignal_service::proto::{addressable_message, conversation_identifier};
    use presage::libsignal_service::prelude::ProtobufMessage;
    run(async {
        let f = Fixture::new().await;
        for ts in [1000, 2000] {
            crate::receive::ingest(&f.core, &f.text(ts, "hi")).await.unwrap();
        }
        crate::send::delete(&f.core, &json!({"thread": f.bob_thread(), "target_author": f.bob.to_string(), "target_ts": 1000, "scope": "me"}))
            .await
            .unwrap();
        crate::send::thread_delete(&f.core, &json!({"thread": f.bob_thread()})).unwrap();
        let syncs: Vec<sync_message::DeleteForMe> = f
            .core
            .db
            .borrow()
            .outbox_items()
            .unwrap()
            .iter()
            .filter(|i| i.kind == "sync")
            .map(|i| {
                use base64::Engine;
                let bytes = base64::engine::general_purpose::STANDARD.decode(i.payload["proto"].as_str().unwrap()).unwrap();
                match SyncMessage::decode(bytes.as_slice()).unwrap().content {
                    Some(sync_message::Content::DeleteForMe(d)) => d,
                    other => panic!("unexpected sync {other:?}"),
                }
            })
            .collect();
        assert_eq!(syncs.len(), 2);
        let m = &syncs[0].message_deletes[0];
        assert_eq!(
            m.conversation.as_ref().unwrap().identifier,
            Some(conversation_identifier::Identifier::ThreadServiceId(f.bob.to_string()))
        );
        assert_eq!(m.messages[0].author, Some(addressable_message::Author::AuthorServiceId(f.bob.to_string())));
        assert_eq!(m.messages[0].sent_timestamp, Some(1000));
        let c = &syncs[1].conversation_deletes[0];
        assert_eq!(c.is_full_delete, Some(true));
        assert_eq!(c.most_recent_messages.iter().map(|a| a.sent_timestamp).collect::<Vec<_>>(), vec![Some(2000)]);
    });
}

#[test]
fn no_notifications_before_a_linked_device_knows_the_chat_state() {
    run(async {
        let f = Fixture::new().await;
        f.core.db.borrow().kv_set("primary", "0").unwrap();
        crate::receive::ingest(&f.core, &f.text(1000, "early")).await.unwrap();
        let events = f.take_events();
        assert!(events.iter().any(|e| e["ev"] == "message_new"));
        assert!(!events.iter().any(|e| e["ev"] == "notify"));
        // After the first storage service read (here: it failed), notifications come.
        crate::sync::set(&f.core, "groups", "failed", None, Some("offline"));
        crate::receive::ingest(&f.core, &f.text(2000, "later")).await.unwrap();
        assert!(f.take_events().iter().any(|e| e["ev"] == "notify"));
    });
}

#[test]
fn late_scheduled_messages_are_not_sent() {
    run(async {
        let f = Fixture::new().await;
        crate::receive::ingest(&f.core, &f.text(1000, "hi")).await.unwrap();
        let thread = f.bob_thread();
        let limit = crate::scheduled::LATE_LIMIT_MS;
        let now = crate::timeline::now_ms();
        let schedule = |at: i64, body: &str| f.core.db.borrow().scheduled_add(&thread, at, &json!({"body": body})).unwrap();
        // The device was off at the time: too late. A little late (asleep, offline): still sent, but only until
        // the limit.
        schedule(now - limit - 60_000, "Ich fange jetzt an");
        let slightly = now - 5 * 60_000;
        schedule(slightly, "Bin gleich da");
        crate::scheduled::release_due(&f.core);
        let all = messages(&f);
        let late = all.iter().find(|m| m["body"] == "Ich fange jetzt an").unwrap();
        assert_eq!(late["status"], "failed");
        let sent = all.iter().find(|m| m["body"] == "Bin gleich da").unwrap();
        assert_eq!(sent["status"], "pending");
        assert_eq!(system_bodies(&f, &thread), vec![("send_failed:too_late".to_owned(), true, f.me.to_string())]);
        let items = f.core.db.borrow().outbox_items().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].payload["send_by"], slightly + limit);
        assert!(f.query(json!({"q": "scheduled"})).as_array().unwrap().is_empty());
        // The chat list shows that the newest message failed, not the note.
        assert_eq!(f.query(json!({"q": "thread", "thread": thread}))["last_snippet"], "Bin gleich da");

        // Still queued at its limit (offline all the time): given up, also without a connection.
        let mut payload = items[0].payload.clone();
        payload["send_by"] = json!(crate::timeline::now_ms() - 1);
        f.core.db.borrow().outbox_set_payload(items[0].id, &payload).unwrap();
        assert_eq!(crate::send::give_up_late(&f.core), None);
        assert_eq!(f.query(json!({"q": "message", "id": sent["id"]}))["status"], "failed");
        assert_eq!(f.core.db.borrow().outbox_len().unwrap(), 0);
        assert_eq!(system_bodies(&f, &thread).len(), 2);

        // A message sent by hand has no limit.
        crate::send::send(&f.core, &json!({"thread": thread, "body": "von Hand"})).await.unwrap();
        assert_eq!(crate::send::give_up_late(&f.core), None);
        assert_eq!(f.core.db.borrow().outbox_len().unwrap(), 1);
        // A queued scheduled message tells the worker when to give it up.
        schedule(crate::timeline::now_ms() - 1000, "gleich");
        crate::scheduled::release_due(&f.core);
        let by = f.core.db.borrow().outbox_items().unwrap()[1].payload["send_by"].as_i64().unwrap();
        assert_eq!(crate::send::give_up_late(&f.core), Some(by + 1));
    });
}

#[test]
fn scheduled_messages_of_an_unlinked_device_are_not_sent() {
    run(async {
        let f = Fixture::new().await;
        crate::receive::ingest(&f.core, &f.text(1000, "hi")).await.unwrap();
        let thread = f.bob_thread();
        let due = crate::timeline::now_ms() - 1000;
        f.core.db.borrow().scheduled_add(&thread, due, &json!({"body": "morgens"})).unwrap();
        // The stored registration could not be loaded at start: no proof of anything, the message waits.
        let net = f.core.net.borrow_mut().take();
        f.core.db.borrow().kv_set("state", "registered").unwrap();
        assert!(!crate::account::not_linked(&f.core));
        crate::scheduled::release_due(&f.core);
        assert_eq!(f.query(json!({"q": "scheduled"})).as_array().unwrap().len(), 1);
        // Unlinked (or being linked again): due messages fail at once and never go out.
        for state in ["unlinked", "linking"] {
            f.core.db.borrow().kv_set("state", state).unwrap();
            assert!(crate::account::not_linked(&f.core), "{state}");
        }
        crate::scheduled::release_due(&f.core);
        assert!(f.query(json!({"q": "scheduled"})).as_array().unwrap().is_empty());
        let m = messages(&f).into_iter().find(|m| m["body"] == "morgens").unwrap();
        assert_eq!(m["status"], "failed");
        assert_eq!(system_bodies(&f, &thread), vec![("send_failed:not_linked".to_owned(), true, f.me.to_string())]);
        assert_eq!(f.core.db.borrow().outbox_len().unwrap(), 0);
        *f.core.net.borrow_mut() = net;
        assert!(!crate::account::not_linked(&f.core));
    });
}

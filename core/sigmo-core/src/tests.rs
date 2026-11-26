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
use crate::timeline::Timeline;

struct Collect(Arc<Mutex<Vec<Value>>>);

impl EventSink for Collect {
    fn deliver(&self, json: &str) {
        self.0.lock().unwrap().push(serde_json::from_str(json).unwrap());
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    core: Rc<Core>,
    events: Arc<Mutex<Vec<Value>>>,
    me: Uuid,
    bob: Uuid,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = Config { data_dir: dir.path().to_owned(), db_key: String::new(), servers: SignalServers::Staging };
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
        let core = Rc::new(Core::new(config, Emitter(Arc::new(Collect(events.clone()))), timeline, store));
        core.db.borrow_mut().set_self_aci(&me.to_string()).unwrap();
        *core.manager.borrow_mut() = Some(manager);
        Self { _dir: dir, core, events, me, bob: Uuid::new_v4() }
    }

    fn content(&self, sender: Uuid, ts: u64, body: ContentBody) -> Content {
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

    fn text(&self, ts: u64, body: &str) -> Content {
        self.content(
            self.bob,
            ts,
            DataMessage { body: Some(body.into()), timestamp: Some(ts), ..Default::default() }.into(),
        )
    }

    fn bob_thread(&self) -> String {
        format!("c:{}", self.bob)
    }

    fn take_events(&self) -> Vec<Value> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }

    fn names(events: &[Value]) -> Vec<String> {
        events.iter().map(|e| e["ev"].as_str().unwrap_or_default().to_owned()).collect()
    }

    fn query(&self, q: Value) -> Value {
        self.core.db.borrow().query(&q).unwrap()
    }
}

fn run<F: std::future::Future<Output = ()>>(f: F) {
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
        assert_eq!(f.core.db.borrow().outbox_len().unwrap(), 0);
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
        let manager = f.core.manager().unwrap();
        crate::account::activate(&f.core, manager).await;
        assert_eq!(f.core.db.borrow().self_aci(), f.me.to_string());
        let threads = f.query(json!({"q": "threads"}));
        assert!(threads.as_array().unwrap().iter().all(|t| t["id"] != f.bob_thread()));
        // Activating the same account again keeps its history.
        crate::receive::ingest(&f.core, &f.text(2000, "new")).await.unwrap();
        let manager = f.core.manager().unwrap();
        crate::account::activate(&f.core, manager).await;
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
            json!({"read_receipts": true, "typing_indicators": true, "link_previews": false})
        );
        crate::options::apply(&f.core);
        assert!(!presage::model::previews::link_previews_enabled());

        assert!(crate::options::set_options(&f.core, &json!({"read_receipts": "no"})).await.is_err());
        let o = crate::options::set_options(&f.core, &json!({"read_receipts": false, "typing_indicators": false}))
            .await
            .unwrap();
        assert_eq!(o, json!({"read_receipts": false, "typing_indicators": false, "link_previews": false}));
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
            json!({"read_receipts": true, "typing_indicators": false, "link_previews": true})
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
    let proof = MessageSenderError::ProofRequired { token: "t1".into(), options: vec!["recaptcha".into()] };
    let e = anyhow::Error::new(PErr::MessageSenderError(Box::new(proof))).context("sending");
    assert_eq!(classify(&e), Failure::Proof { token: "t1".into(), options: vec!["recaptcha".into()] });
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
            options: vec!["recaptcha".into(), "pushChallenge".into()],
        };
        let e = anyhow::Error::new(PErr::MessageSenderError(Box::new(proof)));
        assert!(!crate::send::on_send_error(&f.core, &item, &e));
        let ev = f.take_events();
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0], json!({"ev": "captcha_required", "scope": "send", "token": "tok", "options": ["recaptcha", "pushChallenge"]}));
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
        assert!(crate::send::on_send_error(&f.core, &item, &e));
        assert_eq!(f.query(json!({"q": "message", "id": id}))["status"], "failed");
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
    assert!(r.is_err());
    // An encrypted store opened with the wrong key as well.
    let dir = tempfile::tempdir().unwrap();
    drop(crate::core::start(Config::new(dir.path(), "right"), Box::new(Nop)).unwrap());
    std::fs::remove_file(dir.path().join("sigmo.db")).unwrap();
    assert!(crate::core::start(Config::new(dir.path(), "wrong"), Box::new(Nop)).is_err());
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

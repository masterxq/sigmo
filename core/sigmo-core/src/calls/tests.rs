// SPDX-License-Identifier: AGPL-3.0-or-later
//! Call tests without RingRTC: the rules before anything rings, the active call and its events, the history and
//! the sync with the other devices. A recording engine stands in for RingRTC and the tests play its events.

use std::cell::RefCell;
use std::rc::Rc;

use presage::libsignal_service::content::ContentBody;
use presage::libsignal_service::proto::sync_message::{call_event, call_log_event, CallEvent, CallLogEvent};
use presage::libsignal_service::proto::{CallMessage, SyncMessage};
use presage::libsignal_service::protocol::{IdentityKeyPair, IdentityKeyStore, ProtocolAddress};
use presage::store::{StateStore, Store};
use presage::libsignal_service::prelude::ProtobufMessage;
use serde_json::{json, Value};
use uuid::Uuid;

use super::engine::{EndReason, Engine, Event, IceServer, Offer, State};
use super::signaling::{self, HangupKind, Signal};
use crate::tests::{run, Fixture};

/// Records the commands of the core.
#[derive(Default)]
struct Recorder(RefCell<Vec<String>>);

impl Recorder {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.borrow_mut())
    }
    fn log(&self, s: String) {
        self.0.borrow_mut().push(s);
    }
}

impl Engine for Recorder {
    fn start(&self, peer: &str, video: bool, local_device: u32) -> anyhow::Result<u64> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1000);
        let call_id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.log(format!("start {peer} video={video} device={local_device} -> {call_id}"));
        Ok(call_id)
    }
    fn proceed(&self, call_id: u64, ice: Vec<IceServer>, low_data: bool, relay_only: bool) -> anyhow::Result<()> {
        self.log(format!("proceed {call_id} servers={} low_data={low_data} relay_only={relay_only}", ice.len()));
        Ok(())
    }
    fn accept(&self, call_id: u64) -> anyhow::Result<()> {
        self.log(format!("accept {call_id}"));
        Ok(())
    }
    fn hangup(&self) -> anyhow::Result<()> {
        self.log("hangup".into());
        Ok(())
    }
    fn set_mic(&self, on: bool) -> anyhow::Result<()> {
        self.log(format!("mic {on}"));
        Ok(())
    }
    fn set_video(&self, on: bool) -> anyhow::Result<()> {
        self.log(format!("video {on}"));
        Ok(())
    }
    fn set_low_data(&self, low: bool) -> anyhow::Result<()> {
        self.log(format!("low_data {low}"));
        Ok(())
    }
    fn received_offer(&self, peer: &str, call_id: u64, offer: Offer) -> anyhow::Result<()> {
        self.log(format!(
            "offer {peer} {call_id} video={} from={} to={} keys={}/{}",
            offer.video,
            offer.sender_device,
            offer.receiver_device,
            offer.sender_identity.len(),
            offer.receiver_identity.len()
        ));
        Ok(())
    }
    fn received_answer(&self, peer: &str, call_id: u64, sender_device: u32, _opaque: Vec<u8>, theirs: Vec<u8>, ours: Vec<u8>) -> anyhow::Result<()> {
        self.log(format!("answer {peer} {call_id} from={sender_device} keys={}/{}", theirs.len(), ours.len()));
        Ok(())
    }
    fn received_ice(&self, peer: &str, call_id: u64, sender_device: u32, candidates: Vec<Vec<u8>>) -> anyhow::Result<()> {
        self.log(format!("ice {peer} {call_id} from={sender_device} n={}", candidates.len()));
        Ok(())
    }
    fn received_hangup(&self, peer: &str, call_id: u64, sender_device: u32, hangup: HangupKind) -> anyhow::Result<()> {
        self.log(format!("hangup {peer} {call_id} from={sender_device} {hangup:?}"));
        Ok(())
    }
    fn received_busy(&self, peer: &str, call_id: u64, sender_device: u32) -> anyhow::Result<()> {
        self.log(format!("busy {peer} {call_id} from={sender_device}"));
        Ok(())
    }
    fn message_sent(&self, call_id: u64, ok: bool) -> anyhow::Result<()> {
        self.log(format!("sent {call_id} {ok}"));
        Ok(())
    }
}

struct Calls {
    f: Fixture,
    engine: Rc<Recorder>,
    /// Keeps the engine's event channel open.
    _events: tokio::sync::mpsc::UnboundedSender<Event>,
}

impl Calls {
    async fn new() -> Self {
        let f = Fixture::new().await;
        let store = f.core.store.clone();
        let mut rng = rand::rng();
        store.set_aci_identity_key_pair(IdentityKeyPair::generate(&mut rng)).await.unwrap();
        let bob = IdentityKeyPair::generate(&mut rng);
        let address = ProtocolAddress::new(f.bob.to_string(), 1u8.try_into().unwrap());
        store.aci_protocol_store().save_identity(&address, bob.identity_key()).await.unwrap();
        let engine = Rc::new(Recorder::default());
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        super::install(&f.core, engine.clone(), rx);
        Self { f, engine, _events: tx }
    }

    /// Bob is someone we wrote to (an accepted chat).
    fn bob_is_known(&self) {
        let db = self.f.core.db.borrow();
        db.upsert_contact(&self.f.bob.to_string(), "Bob", "", "", "").unwrap();
    }

    async fn receive(&self, from: Uuid, ts: u64, cm: CallMessage) {
        let content = self.f.content(from, ts, ContentBody::CallMessage(cm));
        crate::receive::ingest(&self.f.core, &content).await.unwrap();
    }

    fn event(&self, ev: Event) {
        super::on_event(&self.f.core, ev);
    }

    /// Lets the tasks the core spawned run (fetching TURN servers before `proceed`).
    async fn settle(&self) {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    fn bob(&self) -> String {
        self.f.bob.to_string()
    }

    fn states(&self) -> Vec<Value> {
        self.f.take_events().into_iter().filter(|e| e["ev"] == "call_state").collect()
    }

    fn call_messages(&self) -> Vec<Value> {
        self.f.query(json!({"q": "calls"})).as_array().unwrap().clone()
    }

    fn sent(&self) -> Vec<super::SentSignal> {
        std::mem::take(&mut *self.f.core.calls.sent.borrow_mut())
    }

    /// Sync messages queued for our other devices.
    fn syncs(&self) -> Vec<SyncMessage> {
        use base64::Engine as _;
        let items = self.f.core.db.borrow().outbox_items().unwrap();
        items
            .into_iter()
            .filter(|i| i.kind == "sync")
            .map(|i| {
                let bytes = base64::engine::general_purpose::STANDARD.decode(i.payload["proto"].as_str().unwrap()).unwrap();
                SyncMessage::decode(bytes.as_slice()).unwrap()
            })
            .collect()
    }

    fn call_events(&self) -> Vec<CallEvent> {
        self.syncs()
            .into_iter()
            .filter_map(|s| match s.content {
                Some(presage::libsignal_service::proto::sync_message::Content::CallEvent(e)) => Some(e),
                _ => None,
            })
            .collect()
    }

    fn active(&self) -> Value {
        self.f.core.calls.shared.get()
    }
}

fn offer(call_id: u64, video: bool) -> CallMessage {
    signaling::to_proto(call_id, &Signal::Offer { video, opaque: vec![1, 2, 3] }, None)
}

#[test]
fn incoming_call_rings_is_accepted_and_ends_with_one_history_entry() {
    run(async {
        let c = Calls::new().await;
        c.bob_is_known();
        let bob = c.bob();
        let now = crate::timeline::now_ms() as u64;
        c.receive(c.f.bob, now, offer(77, true)).await;
        let log = c.engine.take();
        assert_eq!(log.len(), 1, "{log:?}");
        assert!(log[0].starts_with(&format!("offer {bob} 77 video=true from=1 to=")), "{log:?}");
        assert!(log[0].ends_with("keys=32/32"), "identity keys without their type byte: {log:?}");
        // ICE of the same call goes to the engine in order.
        let ice = signaling::to_proto(77, &Signal::Ice { candidates: vec![vec![1], vec![2]] }, None);
        c.receive(c.f.bob, now + 1, ice).await;
        assert_eq!(c.engine.take(), vec![format!("ice {bob} 77 from=1 n=2")]);

        // RingRTC starts the call; the interface learns about it only once it rings.
        c.event(Event::Start { peer: bob.clone(), call_id: 77, outgoing: false, video: true });
        c.settle().await;
        assert_eq!(c.engine.take(), vec!["mic true".to_owned(), "video false".to_owned(), "proceed 77 servers=0 low_data=false relay_only=false".to_owned()]);
        assert!(c.states().is_empty());
        assert_eq!(c.active(), Value::Null);
        c.event(Event::State { call_id: 77, state: State::Ringing });
        let states = c.states();
        assert_eq!(states.len(), 1);
        let s = &states[0];
        assert_eq!((s["state"].as_str(), s["direction"].as_str(), s["video"].as_bool()), (Some("incoming"), Some("incoming"), Some(true)));
        assert_eq!(s["call_id"], "77");
        assert_eq!(s["thread"], c.f.bob_thread());
        assert_eq!((s["mic"].as_bool(), s["local_video"].as_bool()), (Some(true), Some(false)));
        assert_eq!(c.active()["state"], "incoming");
        let calls = c.call_messages();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["kind"], "call");
        assert_eq!(calls[0]["call"]["outcome"], "missed", "a ringing call is missed until accepted");
        assert!(calls[0]["call"].get("_status").is_none(), "private fields stay inside");

        // Accept with the camera on.
        let r = super::accept(&c.f.core, &json!({"call_id": "77", "video": true})).unwrap();
        assert_eq!(r["call_id"], "77");
        assert_eq!(c.engine.take(), vec!["accept 77".to_owned(), "video true".to_owned()]);
        assert_eq!(c.states()[0]["state"], "connecting");
        c.event(Event::State { call_id: 77, state: State::Connected });
        let s = c.states().remove(0);
        assert_eq!(s["state"], "connected");
        assert!(s["connected_at"].as_i64().unwrap() > 0);
        assert_eq!(c.call_messages()[0]["call"]["outcome"], "accepted");
        let events = c.call_events();
        assert_eq!(events.len(), 1, "accepted goes to the other devices");
        assert_eq!(events[0].event(), call_event::Event::Accepted);
        assert_eq!(events[0].direction(), call_event::Direction::Incoming);
        assert_eq!(events[0].r#type(), call_event::Type::VideoCall);
        assert_eq!(events[0].call_id, Some(77));
        assert_eq!(events[0].conversation_id.as_deref(), Some(c.f.bob.as_bytes().as_slice()));

        c.event(Event::RemoteMedia { peer: bob.clone(), video: true, enabled: true });
        assert_eq!(c.states()[0]["remote_video"], true);
        c.event(Event::Relayed { relayed: true });
        assert_eq!(c.states()[0]["relayed"], true);
        super::set(&c.f.core, &json!({"call_id": "77", "mic": false})).unwrap();
        assert_eq!(c.engine.take(), vec!["mic false".to_owned()]);
        assert_eq!(c.states()[0]["mic"], false);

        c.event(Event::Ended { call_id: 77, reason: EndReason::RemoteHangup });
        let s = c.states().remove(0);
        assert_eq!((s["state"].as_str(), s["reason"].as_str()), (Some("ended"), Some("hangup_remote")));
        assert_eq!(c.active(), Value::Null);
        let calls = c.call_messages();
        assert_eq!(calls.len(), 1, "exactly one entry per call");
        assert_eq!(calls[0]["call"]["outcome"], "accepted");
        assert!(calls[0]["call"]["duration_ms"].as_i64().unwrap() >= 0);
        assert_eq!(c.call_events().len(), 1, "no second sync for an unchanged status");
        assert!(super::accept(&c.f.core, &json!({"call_id": "77"})).unwrap_err().to_string().starts_with("not_found"));
    });
}

#[test]
fn strangers_and_blocked_contacts_do_not_ring() {
    run(async {
        let c = Calls::new().await;
        let bob = c.bob();
        let now = crate::timeline::now_ms() as u64;
        // Bob is a stranger: the caller is told that we have to accept them first.
        c.receive(c.f.bob, now, offer(5, false)).await;
        assert!(c.engine.take().is_empty(), "nothing rings");
        let sent = c.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0].0.as_str(), sent[0].1), (bob.as_str(), 5));
        assert!(matches!(sent[0].3, Signal::Hangup(HangupKind::NeedPermission(Some(_)))));
        let calls = c.call_messages();
        assert_eq!(calls.len(), 1);
        assert_eq!((calls[0]["call"]["outcome"].as_str(), calls[0]["call"]["direction"].as_str()), (Some("missed"), Some("incoming")));
        assert!(c.call_events().is_empty(), "missed calls stay on this device");
        assert!(c.states().is_empty());

        // Known, but blocked: dropped like everything of a blocked contact, the caller learns nothing.
        c.bob_is_known();
        c.f.core.db.borrow().set_contact_blocked(&bob, true).unwrap();
        c.receive(c.f.bob, now + 10, offer(6, true)).await;
        assert!(c.engine.take().is_empty());
        assert!(c.sent().is_empty());
        assert_eq!(c.call_messages().len(), 1);
        assert_eq!(
            super::start(&c.f.core, &json!({"thread": c.f.bob_thread(), "video": false})).unwrap_err().to_string(),
            "blocked"
        );

        // Known and not blocked: it rings.
        c.f.core.db.borrow().set_contact_blocked(&bob, false).unwrap();
        c.receive(c.f.bob, now + 20, offer(7, false)).await;
        assert_eq!(c.engine.take().len(), 1);
    });
}

#[test]
fn outgoing_call_is_answered_or_not() {
    run(async {
        let c = Calls::new().await;
        let bob = c.bob();
        let thread = c.f.bob_thread();
        assert_eq!(super::start(&c.f.core, &json!({"thread": "n:self"})).unwrap_err().to_string(), "not_supported");
        let r = super::start(&c.f.core, &json!({"thread": thread, "video": false})).unwrap();
        let call_id: u64 = r["call_id"].as_str().unwrap().parse().unwrap();
        assert_eq!(c.engine.take(), vec!["mic true".to_owned(), "video false".to_owned(), format!("start {bob} video=false device=1 -> {call_id}")]);
        let s = c.states().remove(0);
        assert_eq!((s["state"].as_str(), s["direction"].as_str()), (Some("outgoing"), Some("outgoing")));
        assert_eq!(c.active()["call_id"], call_id.to_string());
        assert_eq!(c.call_messages()[0]["call"]["outcome"], "unanswered");
        assert_eq!(c.call_messages()[0]["outgoing"], true);
        assert_eq!(super::start(&c.f.core, &json!({"thread": thread})).unwrap_err().to_string(), "busy");

        // Signaling of the engine goes to the peer's devices.
        c.event(Event::Send { peer: bob.clone(), call_id, device: None, signal: Signal::Offer { video: false, opaque: vec![9] } });
        assert_eq!(c.sent().len(), 1);
        c.event(Event::State { call_id, state: State::Ringing });
        assert_eq!(c.states()[0]["state"], "ringing");
        // The callee is busy.
        c.event(Event::Ended { call_id, reason: EndReason::RemoteBusy });
        let s = c.states().remove(0);
        assert_eq!((s["state"].as_str(), s["reason"].as_str()), (Some("ended"), Some("busy")));
        assert_eq!(c.call_messages()[0]["call"]["outcome"], "busy");
        assert!(c.call_events().is_empty());

        // Second call: the callee declines.
        let r = super::start(&c.f.core, &json!({"thread": thread, "video": true})).unwrap();
        let second: u64 = r["call_id"].as_str().unwrap().parse().unwrap();
        c.event(Event::Ended { call_id: second, reason: EndReason::RemoteHangup });
        assert_eq!(c.states().last().unwrap()["reason"], "declined_remote");
        let calls = c.call_messages();
        assert_eq!(calls.len(), 2);
        assert_eq!((calls[0]["call"]["outcome"].as_str(), calls[0]["call"]["video"].as_bool()), (Some("declined"), Some(true)));
        let events = c.call_events();
        assert_eq!(events.len(), 1);
        assert_eq!((events[0].event(), events[0].direction()), (call_event::Event::NotAccepted, call_event::Direction::Outgoing));

        // Third call: we give up before an answer.
        let r = super::start(&c.f.core, &json!({"thread": thread})).unwrap();
        let third: u64 = r["call_id"].as_str().unwrap().parse().unwrap();
        c.engine.take();
        super::hangup(&c.f.core, &json!({"call_id": third.to_string()})).unwrap();
        assert_eq!(c.engine.take(), vec!["hangup".to_owned()]);
        c.event(Event::Ended { call_id: third, reason: EndReason::LocalHangup });
        assert_eq!(c.states().last().unwrap()["reason"], "hangup_local");
        assert_eq!(c.call_messages()[0]["call"]["outcome"], "unanswered");
    });
}

#[test]
fn declining_and_other_devices() {
    run(async {
        let c = Calls::new().await;
        c.bob_is_known();
        let bob = c.bob();
        let now = crate::timeline::now_ms() as u64;
        for (call_id, reason, local, outcome) in [
            (1u64, EndReason::LocalHangup, true, "declined"),
            (2, EndReason::AcceptedElsewhere, false, "accepted"),
            (3, EndReason::DeclinedElsewhere, false, "missed"),
            (4, EndReason::RemoteHangup, false, "missed"),
            (5, EndReason::Timeout, false, "missed"),
        ] {
            c.receive(c.f.bob, now + call_id, offer(call_id, false)).await;
            c.event(Event::Start { peer: bob.clone(), call_id, outgoing: false, video: false });
            c.event(Event::State { call_id, state: State::Ringing });
            if local {
                super::decline(&c.f.core, &json!({"call_id": call_id.to_string()})).unwrap();
                assert!(c.engine.take().contains(&"hangup".to_owned()));
            }
            c.event(Event::Ended { call_id, reason });
            let s = c.states().pop().unwrap();
            let expected = match reason {
                EndReason::LocalHangup => "declined_local",
                EndReason::AcceptedElsewhere => "accepted_elsewhere",
                EndReason::DeclinedElsewhere => "declined_elsewhere",
                _ => "missed",
            };
            assert_eq!(s["reason"], expected, "{reason:?}");
            let calls = c.call_messages();
            assert_eq!(calls[0]["call"]["call_id"], call_id.to_string());
            assert_eq!(calls[0]["call"]["outcome"], outcome, "{reason:?}");
        }
        let events: Vec<_> = c.call_events().into_iter().map(|e| (e.call_id.unwrap(), e.event())).collect();
        assert_eq!(events, vec![(1, call_event::Event::NotAccepted), (2, call_event::Event::Accepted)]);

        // A call while another one is active: RingRTC answers busy, the history shows it as missed.
        c.receive(c.f.bob, now + 100, offer(50, false)).await;
        c.event(Event::Start { peer: bob.clone(), call_id: 50, outgoing: false, video: false });
        c.event(Event::State { call_id: 50, state: State::Ringing });
        c.receive(c.f.bob, now + 101, offer(51, true)).await;
        c.event(Event::Ended { call_id: 51, reason: EndReason::OfferWhileActive });
        assert_eq!(c.active()["call_id"], "50", "the first call goes on");
        let calls = c.call_messages();
        assert_eq!((calls[0]["call"]["call_id"].as_str(), calls[0]["call"]["outcome"].as_str()), (Some("51"), Some("missed")));
    });
}

#[test]
fn history_follows_the_other_devices() {
    run(async {
        let c = Calls::new().await;
        let peer = c.f.bob;
        let ts = crate::timeline::now_ms() as u64 - 60_000;
        let event = |call_id: u64, direction: call_event::Direction, event: call_event::Event| {
            let e = CallEvent {
                conversation_id: Some(peer.as_bytes().to_vec()),
                call_id: Some(call_id),
                timestamp: Some(ts + call_id),
                r#type: Some(call_event::Type::AudioCall.into()),
                direction: Some(direction.into()),
                event: Some(event.into()),
            };
            SyncMessage {
                content: Some(presage::libsignal_service::proto::sync_message::Content::CallEvent(e)),
                ..Default::default()
            }
        };
        let me = c.f.me;
        let sync = |m: SyncMessage| c.f.content(me, ts, ContentBody::SynchronizeMessage(m));
        // The phone made a call that was answered: a new outgoing entry here.
        crate::receive::ingest(&c.f.core, &sync(event(10, call_event::Direction::Outgoing, call_event::Event::Accepted))).await.unwrap();
        let calls = c.call_messages();
        assert_eq!(calls.len(), 1);
        assert_eq!((calls[0]["outgoing"].as_bool(), calls[0]["call"]["outcome"].as_str()), (Some(true), Some("accepted")));
        assert_eq!(calls[0]["ts"], ts as i64 + 10);
        assert_eq!(calls[0]["thread"], c.f.bob_thread());
        // A call that rang here was declined on the phone.
        c.bob_is_known();
        c.receive(peer, ts + 20, offer(20, false)).await;
        c.event(Event::Start { peer: peer.to_string(), call_id: 20, outgoing: false, video: false });
        c.event(Event::State { call_id: 20, state: State::Ringing });
        crate::receive::ingest(&c.f.core, &sync(event(20, call_event::Direction::Incoming, call_event::Event::NotAccepted))).await.unwrap();
        assert_eq!(c.call_messages()[0]["call"]["outcome"], "missed");
        // Deleted on the phone: gone here, and later news about the call do not bring it back.
        c.f.take_events();
        crate::receive::ingest(&c.f.core, &sync(event(10, call_event::Direction::Outgoing, call_event::Event::Delete))).await.unwrap();
        assert_eq!(c.call_messages().len(), 1);
        assert!(c.f.take_events().iter().any(|e| e["ev"] == "message_removed"));
        crate::receive::ingest(&c.f.core, &sync(event(10, call_event::Direction::Outgoing, call_event::Event::Accepted))).await.unwrap();
        assert_eq!(c.call_messages().len(), 1);
        // Cleared on the phone up to a time.
        let clear = CallLogEvent {
            r#type: Some(call_log_event::Type::Clear.into()),
            timestamp: Some(ts + 30),
            conversation_id: None,
            call_id: None,
        };
        let m = SyncMessage {
            content: Some(presage::libsignal_service::proto::sync_message::Content::CallLogEvent(clear)),
            ..Default::default()
        };
        crate::receive::ingest(&c.f.core, &sync(m)).await.unwrap();
        assert!(c.call_messages().is_empty());
        assert!(c.call_events().is_empty(), "news from the other devices are not sent back");
    });
}

#[test]
fn a_result_of_another_device_of_ours_stops_the_ringing_here() {
    run(async {
        let c = Calls::new().await;
        c.bob_is_known();
        let bob = c.bob();
        let now = crate::timeline::now_ms() as u64;
        let me = c.f.me;
        // A CallEvent of our device 3 about the call `call_id` with Bob.
        let sync = |call_id: u64, direction: call_event::Direction, event: call_event::Event| {
            let e = CallEvent {
                conversation_id: Some(c.f.bob.as_bytes().to_vec()),
                call_id: Some(call_id),
                timestamp: Some(now + call_id),
                r#type: Some(call_event::Type::AudioCall.into()),
                direction: Some(direction.into()),
                event: Some(event.into()),
            };
            let m = SyncMessage { content: Some(presage::libsignal_service::proto::sync_message::Content::CallEvent(e)), ..Default::default() };
            let mut content = c.f.content(me, now + 1000 + call_id, ContentBody::SynchronizeMessage(m));
            content.metadata.sender_device = 3u8.try_into().unwrap();
            content
        };
        let ring = |call_id: u64| {
            c.event(Event::Start { peer: bob.clone(), call_id, outgoing: false, video: false });
            c.event(Event::State { call_id, state: State::Ringing });
        };

        // Accepted on our device 3: the engine ends the call here as on the caller's hangup, which may come late
        // or not at all; nothing goes out.
        c.receive(c.f.bob, now + 30, offer(30, false)).await;
        ring(30);
        c.settle().await;
        c.engine.take();
        crate::receive::ingest(&c.f.core, &sync(30, call_event::Direction::Incoming, call_event::Event::Accepted)).await.unwrap();
        assert_eq!(c.engine.take(), vec![format!("hangup {bob} 30 from=1 AcceptedOnAnotherDevice(3)")]);
        assert!(c.sent().is_empty());
        c.event(Event::Ended { call_id: 30, reason: EndReason::AcceptedElsewhere });
        assert_eq!(c.states().pop().unwrap()["reason"], "accepted_elsewhere");
        assert_eq!(c.call_messages()[0]["call"]["outcome"], "accepted");
        // The caller's hangup arriving afterwards changes nothing.
        let hangup = signaling::to_proto(30, &Signal::Hangup(HangupKind::AcceptedOnAnotherDevice(3)), None);
        c.receive(c.f.bob, now + 31, hangup).await;
        c.engine.take();
        assert!(c.states().is_empty());

        // Declined there.
        c.receive(c.f.bob, now + 40, offer(40, false)).await;
        ring(40);
        c.settle().await;
        c.engine.take();
        crate::receive::ingest(&c.f.core, &sync(40, call_event::Direction::Incoming, call_event::Event::NotAccepted)).await.unwrap();
        assert_eq!(c.engine.take(), vec![format!("hangup {bob} 40 from=1 DeclinedOnAnotherDevice(3)")]);
        c.event(Event::Ended { call_id: 40, reason: EndReason::DeclinedElsewhere });
        assert_eq!(c.states().pop().unwrap()["reason"], "declined_elsewhere");
        assert!(c.call_events().is_empty(), "news from the other devices are not sent back");

        // Not for a call that does not ring here: another call, one accepted here, an outgoing one.
        c.receive(c.f.bob, now + 50, offer(50, false)).await;
        ring(50);
        c.settle().await;
        c.engine.take();
        crate::receive::ingest(&c.f.core, &sync(51, call_event::Direction::Incoming, call_event::Event::Accepted)).await.unwrap();
        crate::receive::ingest(&c.f.core, &sync(50, call_event::Direction::Outgoing, call_event::Event::Accepted)).await.unwrap();
        assert!(c.engine.take().is_empty());
        let fifty = c.call_messages().into_iter().find(|m| m["call"]["call_id"] == "50").unwrap();
        assert_eq!(fifty["call"]["direction"], "incoming", "a call event of the other direction is not about it");
        super::accept(&c.f.core, &json!({"call_id": "50"})).unwrap();
        c.engine.take();
        crate::receive::ingest(&c.f.core, &sync(50, call_event::Direction::Incoming, call_event::Event::Accepted)).await.unwrap();
        assert!(c.engine.take().is_empty(), "accepted here meanwhile");
    });
}

#[test]
fn deleting_and_clearing_the_history_reaches_the_other_devices() {
    run(async {
        let c = Calls::new().await;
        let peer = c.f.bob.to_string();
        let ts = crate::timeline::now_ms();
        for call_id in [1u64, 2, 3] {
            let call = super::history::Call { call_id, peer: peer.clone(), incoming: call_id != 2, video: false, ts: ts + call_id as i64 };
            super::history::local_event(&c.f.core, &call, super::history::Event::Missed, Default::default(), None);
        }
        assert_eq!(c.call_messages().len(), 3);
        // Calls do not count as unread and do not become the chat's snippet.
        let thread = c.f.query(json!({"q": "thread", "thread": c.f.bob_thread()}));
        assert_eq!((thread["unread"].as_i64(), thread["last_snippet"].as_str()), (Some(0), Some("")));
        c.f.take_events();
        let r = super::history::delete(&c.f.core, &json!({"call_ids": ["2"]})).unwrap();
        assert_eq!(r["removed"], 1);
        assert_eq!(c.call_messages().len(), 2);
        let events = c.call_events();
        assert_eq!(events.len(), 1);
        assert_eq!((events[0].call_id, events[0].event(), events[0].direction()), (Some(2), call_event::Event::Delete, call_event::Direction::Outgoing));
        assert!(c.f.take_events().iter().any(|e| e["ev"] == "message_removed"));
        // A deleted call stays deleted.
        let call = super::history::Call { call_id: 2, peer: peer.clone(), incoming: false, video: false, ts };
        super::history::local_event(&c.f.core, &call, super::history::Event::Accepted, Default::default(), None);
        assert_eq!(c.call_messages().len(), 2);

        let r = super::history::clear(&c.f.core).unwrap();
        assert_eq!(r["removed"], 2);
        assert!(c.call_messages().is_empty());
        let clear: Vec<CallLogEvent> = c
            .syncs()
            .into_iter()
            .filter_map(|s| match s.content {
                Some(presage::libsignal_service::proto::sync_message::Content::CallLogEvent(e)) => Some(e),
                _ => None,
            })
            .collect();
        assert_eq!(clear.len(), 1);
        assert_eq!((clear[0].r#type(), clear[0].timestamp, clear[0].call_id), (call_log_event::Type::Clear, Some(ts as u64 + 3), Some(3)));
        assert_eq!(super::history::clear(&c.f.core).unwrap()["removed"], 0);
    });
}

#[test]
fn hangups_and_answers_reach_the_engine_and_foreign_devices_are_ignored() {
    run(async {
        let c = Calls::new().await;
        c.bob_is_known();
        let bob = c.bob();
        let now = crate::timeline::now_ms() as u64;
        let answer = signaling::to_proto(9, &Signal::Answer { opaque: vec![1] }, Some(1));
        c.receive(c.f.bob, now, answer).await;
        assert_eq!(c.engine.take(), vec![format!("answer {bob} 9 from=1 keys=32/32")]);
        let hangup = signaling::to_proto(9, &Signal::Hangup(HangupKind::AcceptedOnAnotherDevice(4)), None);
        c.receive(c.f.bob, now + 1, hangup).await;
        assert_eq!(c.engine.take(), vec![format!("hangup {bob} 9 from=1 AcceptedOnAnotherDevice(4)")]);
        c.receive(c.f.bob, now + 2, signaling::to_proto(9, &Signal::Busy, None)).await;
        assert_eq!(c.engine.take(), vec![format!("busy {bob} 9 from=1")]);
        // For another device of ours.
        c.receive(c.f.bob, now + 3, signaling::to_proto(9, &Signal::Busy, Some(5))).await;
        assert!(c.engine.take().is_empty());
        // Unknown calls of the interface.
        for cmd in [json!({"call_id": "1"}), json!({}), json!({"call_id": "x"})] {
            assert!(super::hangup(&c.f.core, &cmd).unwrap_err().to_string().starts_with("not_found"));
            assert!(super::set(&c.f.core, &cmd).unwrap_err().to_string().starts_with("not_found"));
        }
    });
}

#[test]
fn muted_chats_ring_only_when_calls_may_break_through() {
    run(async {
        let c = Calls::new().await;
        c.bob_is_known();
        let thread = c.f.bob_thread();
        let now = crate::timeline::now_ms() as u64;
        c.receive(c.f.bob, now, offer(11, false)).await;
        assert_eq!(c.engine.take().len(), 1, "an unmuted chat rings");
        c.f.core.db.borrow().ensure_thread_of(&thread).unwrap();
        c.f.core.db.borrow().set_thread_field(&thread, crate::timeline::ThreadField::Muted, (-1i64).into()).unwrap();
        assert!(c.f.core.db.borrow().thread_muted(&thread, 0).unwrap());

        // Muted, nothing set: silent, a missed call, the caller is not told.
        c.receive(c.f.bob, now + 10, offer(12, false)).await;
        assert!(c.engine.take().is_empty(), "a muted chat does not ring");
        assert!(c.sent().is_empty());
        // (The first call never got to ringing here, so only this one is in the history.)
        let calls = c.call_messages();
        assert_eq!(calls.len(), 1);
        assert_eq!((calls[0]["call"]["call_id"].as_str(), calls[0]["call"]["outcome"].as_str()), (Some("12"), Some("missed")));

        // The account lets calls through muted chats (AccountRecord.notifyForCallsIfMuted = ENABLED).
        let mut inner = crate::storage::wire::Message::default();
        inner.set_varint(56, 1);
        let mut account = crate::storage::wire::Message::default();
        account.set_bytes(4, &inner.encode());
        let put = |raw: &str, kind: i32, thread: &str, record: Vec<u8>| {
            c.f.core
                .db
                .borrow()
                .conn()
                .execute(
                    "INSERT OR REPLACE INTO storage_records (raw_id, kind, thread, record, muted_until, archived, blocked) VALUES (?1, ?2, ?3, ?4, 0, 0, 0)",
                    rusqlite::params![raw, kind, thread, record],
                )
                .unwrap();
        };
        put("account", crate::storage::records::ACCOUNT, crate::ids::SELF_THREAD, account.encode());
        c.receive(c.f.bob, now + 20, offer(13, false)).await;
        assert_eq!(c.engine.take().len(), 1, "the account setting lets it ring");
        assert_eq!(crate::options::current(&c.f.core).calls_when_muted, true);

        // Switched off here: the local value counts until it is written to the account record.
        let o = crate::options::set_options(&c.f.core, &json!({"calls_when_muted": false})).await.unwrap();
        assert_eq!(o["calls_when_muted"], false);
        assert!(crate::storage::is_pending(&c.f.core.db.borrow(), crate::ids::SELF_THREAD, crate::storage::Field::CallsWhenMuted));
        c.receive(c.f.bob, now + 22, offer(15, false)).await;
        assert!(c.engine.take().is_empty(), "the local setting wins over the record");
        crate::options::set_options(&c.f.core, &json!({"calls_when_muted": true})).await.unwrap();
        c.receive(c.f.bob, now + 24, offer(16, false)).await;
        assert_eq!(c.engine.take().len(), 1, "switched on again");

        // The chat says no (ContactRecord.notifyForCallsIfMuted = DISABLED), which wins over the account.
        let mut inner = crate::storage::wire::Message::default();
        inner.set_varint(28, 2);
        let mut contact = crate::storage::wire::Message::default();
        contact.set_bytes(1, &inner.encode());
        put("bob", crate::storage::records::CONTACT, &thread, contact.encode());
        c.receive(c.f.bob, now + 30, offer(14, false)).await;
        assert!(c.engine.take().is_empty(), "the chat's setting wins");
    });
}

#[test]
fn calls_go_only_through_the_relay_when_asked() {
    run(async {
        let c = Calls::new().await;
        c.bob_is_known();
        let bob = c.bob();
        let o = crate::options::set_options(&c.f.core, &json!({"calls_relay": true})).await.unwrap();
        assert_eq!(o["calls_relay"], true);
        c.receive(c.f.bob, crate::timeline::now_ms() as u64, offer(21, false)).await;
        c.engine.take();
        c.event(Event::Start { peer: bob, call_id: 21, outgoing: false, video: false });
        c.settle().await;
        let log = c.engine.take();
        assert!(log.contains(&"proceed 21 servers=0 low_data=false relay_only=true".to_owned()), "{log:?}");
    });
}

#[test]
fn the_core_hangs_up_a_call_when_it_stops_but_not_one_that_rings() {
    run(async {
        let c = Calls::new().await;
        let r = super::start(&c.f.core, &json!({"thread": c.f.bob_thread(), "video": false})).unwrap();
        let call_id: u64 = r["call_id"].as_str().unwrap().parse().unwrap();
        c.engine.take();
        super::shutdown(&c.f.core).await;
        assert_eq!(c.engine.take(), vec!["hangup".to_owned()]);
        c.event(Event::Ended { call_id, reason: EndReason::LocalHangup });

        c.bob_is_known();
        c.receive(c.f.bob, crate::timeline::now_ms() as u64, offer(9, false)).await;
        c.event(Event::Start { peer: c.bob(), call_id: 9, outgoing: false, video: false });
        c.event(Event::State { call_id: 9, state: State::Ringing });
        c.settle().await;
        c.engine.take();
        super::shutdown(&c.f.core).await;
        assert!(c.engine.take().is_empty(), "it goes on ringing on the other devices");
    });
}

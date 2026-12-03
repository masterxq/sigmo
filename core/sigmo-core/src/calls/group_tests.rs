// SPDX-License-Identifier: AGPL-3.0-or-later
//! Group call tests without RingRTC: a recording engine stands in for RingRTC's group call client and the tests
//! play its events (join state, peeks, participants, rings). Covers the mapping to `call_state`, the rules before a
//! ring rings, the evaluation of peeks (`thread.group_call`), the history and its sync.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use presage::libsignal_service::content::ContentBody;
use presage::libsignal_service::prelude::ProtobufMessage;
use presage::libsignal_service::proto::sync_message::{call_event, CallEvent};
use presage::libsignal_service::proto::{data_message, DataMessage, GroupContextV2, SyncMessage};
use serde_json::{json, Value};
use uuid::Uuid;

use super::engine::{
    Connection, Engine, Event, GroupEnd, GroupEvent, GroupMember, IceServer, Join, Offer, Peek, RemoteDevice,
    RingCancel, RingUpdate, VideoRequest,
};
use super::group::call_id_from_era;
use super::history::{transition_group, Event as E, GroupStatus as G};
use super::signaling::HangupKind;
use crate::tests::{run, Fixture};
use crate::timeline::ThreadField;

const MK: [u8; 32] = [7; 32];
const ERA: &str = "0123456789abcdef";

/// Records the group commands of the core; with the flag set, no group call client can be created.
#[derive(Default)]
struct Recorder(RefCell<Vec<String>>, std::cell::Cell<bool>);

impl Recorder {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.borrow_mut())
    }
    fn log(&self, s: String) -> anyhow::Result<()> {
        self.0.borrow_mut().push(s);
        Ok(())
    }
}

impl Engine for Recorder {
    fn start(&self, _peer: &str, _video: bool, _local_device: u32) -> anyhow::Result<u64> {
        Ok(1)
    }
    fn proceed(&self, _call_id: u64, _ice: Vec<IceServer>, _low_data: bool, _relay_only: bool) -> anyhow::Result<()> {
        Ok(())
    }
    fn accept(&self, _call_id: u64) -> anyhow::Result<()> {
        Ok(())
    }
    fn hangup(&self) -> anyhow::Result<()> {
        Ok(())
    }
    fn set_mic(&self, on: bool) -> anyhow::Result<()> {
        self.log(format!("mic {on}"))
    }
    fn set_video(&self, on: bool) -> anyhow::Result<()> {
        self.log(format!("video {on}"))
    }
    fn set_low_data(&self, low: bool) -> anyhow::Result<()> {
        self.log(format!("low_data {low}"))
    }
    fn received_offer(&self, _peer: &str, _call_id: u64, _offer: Offer) -> anyhow::Result<()> {
        Ok(())
    }
    fn received_answer(&self, _: &str, _: u64, _: u32, _: Vec<u8>, _: Vec<u8>, _: Vec<u8>) -> anyhow::Result<()> {
        Ok(())
    }
    fn received_ice(&self, _: &str, _: u64, _: u32, _: Vec<Vec<u8>>) -> anyhow::Result<()> {
        Ok(())
    }
    fn received_hangup(&self, _: &str, _: u64, _: u32, _: HangupKind) -> anyhow::Result<()> {
        Ok(())
    }
    fn received_busy(&self, _: &str, _: u64, _: u32) -> anyhow::Result<()> {
        Ok(())
    }
    fn message_sent(&self, _: u64, _: bool) -> anyhow::Result<()> {
        Ok(())
    }
    fn received_call_message(&self, sender: Uuid, _: u32, _: u32, message: Vec<u8>, _: Duration) -> anyhow::Result<()> {
        self.log(format!("call message {sender} {}", message.len()))
    }
    fn http_response(&self, request_id: u32, response: Option<(u16, Vec<u8>)>) -> anyhow::Result<()> {
        self.log(format!("http response {request_id} {:?}", response.map(|r| r.0)))
    }
    fn group_peek(&self, request_id: u32, _sfu_url: &str, proof: Vec<u8>, members: Vec<GroupMember>) -> anyhow::Result<()> {
        self.log(format!("peek {request_id} proof={} members={}", String::from_utf8_lossy(&proof), members.len()))
    }
    fn group_create(&self, group_id: &[u8], _sfu_url: &str, levels_ms: u32) -> anyhow::Result<u32> {
        if self.1.get() {
            anyhow::bail!("no client");
        }
        self.log(format!("create {} levels={levels_ms}", group_id.len()))?;
        Ok(5)
    }
    fn group_connect(&self, client: u32) -> anyhow::Result<()> {
        self.log(format!("connect {client}"))
    }
    fn group_join(&self, client: u32) -> anyhow::Result<()> {
        self.log(format!("join {client}"))
    }
    fn group_disconnect(&self, client: u32) -> anyhow::Result<()> {
        self.log(format!("disconnect {client}"))
    }
    fn group_delete(&self, client: u32) -> anyhow::Result<()> {
        self.log(format!("delete {client}"))
    }
    fn group_ring(&self, client: u32) -> anyhow::Result<()> {
        self.log(format!("ring {client}"))
    }
    fn group_set_proof(&self, client: u32, proof: Vec<u8>) -> anyhow::Result<()> {
        self.log(format!("proof {client} {}", String::from_utf8_lossy(&proof)))
    }
    fn group_set_members(&self, client: u32, members: Vec<GroupMember>) -> anyhow::Result<()> {
        // The member ids are the members' encrypted ACIs, the same for the same member.
        let distinct = members.iter().map(|m| &m.member_id).collect::<std::collections::HashSet<_>>().len();
        self.log(format!("members {client} n={} distinct={distinct}", members.len()))
    }
    fn group_request_video(&self, client: u32, requests: Vec<VideoRequest>, speaker_height: u16) -> anyhow::Result<()> {
        let list: Vec<String> = requests.iter().map(|r| format!("{}:{}x{}", r.demux_id, r.width, r.height)).collect();
        self.log(format!("video sizes {client} {} speaker={speaker_height}", list.join(",")))
    }
    fn cancel_group_ring(&self, group_id: &[u8], ring_id: i64, reason: Option<RingCancel>) -> anyhow::Result<()> {
        self.log(format!("cancel ring {} {ring_id} {reason:?}", group_id.len()))
    }
}

struct Groups {
    f: Fixture,
    engine: Rc<Recorder>,
    thread: String,
    group: Vec<u8>,
    carol: Uuid,
    _events: tokio::sync::mpsc::UnboundedSender<Event>,
}

impl Groups {
    /// An account in a group with Bob and Carol.
    async fn new() -> Self {
        let f = Fixture::new().await;
        let carol = Uuid::new_v4();
        let thread = crate::ids::group_thread(&MK);
        let group = hex::decode(thread.strip_prefix("g:").unwrap()).unwrap();
        {
            let db = f.core.db.borrow();
            db.ensure_thread(&thread, "group", "Wandern").unwrap();
            db.set_thread_field(&thread, ThreadField::MasterKey, MK.to_vec().into()).unwrap();
            let members = json!([{"aci": f.me.to_string(), "role": "admin"}, {"aci": f.bob.to_string(), "role": "member"},
                                 {"aci": carol.to_string(), "role": "member"}]);
            db.set_thread_field(&thread, ThreadField::Members, members.to_string().into()).unwrap();
            db.set_thread_field(&thread, ThreadField::MemberCount, 3i64.into()).unwrap();
        }
        let engine = Rc::new(Recorder::default());
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        super::install(&f.core, engine.clone(), rx);
        Self { f, engine, thread, group, carol, _events: tx }
    }

    fn event(&self, ev: GroupEvent) {
        super::on_event(&self.f.core, Event::Group(ev));
    }

    async fn settle(&self) {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    fn states(&self) -> Vec<Value> {
        self.f.take_events().into_iter().filter(|e| e["ev"] == "call_state").collect()
    }

    fn calls(&self) -> Vec<Value> {
        self.f.query(json!({"q": "calls"})).as_array().unwrap().clone()
    }

    fn sent(&self) -> Vec<String> {
        std::mem::take(&mut *self.f.core.calls.group.test_log.borrow_mut())
    }

    fn thread(&self) -> Value {
        self.f.query(json!({"q": "thread", "thread": self.thread}))
    }

    fn call_events(&self) -> Vec<CallEvent> {
        use base64::Engine as _;
        let items = self.f.core.db.borrow().outbox_items().unwrap();
        items
            .into_iter()
            .filter(|i| i.kind == "sync")
            .filter_map(|i| {
                let bytes = base64::engine::general_purpose::STANDARD.decode(i.payload["proto"].as_str().unwrap()).unwrap();
                match SyncMessage::decode(bytes.as_slice()).unwrap().content {
                    Some(presage::libsignal_service::proto::sync_message::Content::CallEvent(e)) => Some(e),
                    _ => None,
                }
            })
            .collect()
    }

    fn peek(&self, creator: Uuid, devices: &[(u32, Uuid)]) -> Peek {
        Peek {
            devices: devices.iter().map(|(d, a)| (*d, Some(*a))).collect(),
            pending: 0,
            creator: Some(creator),
            era: Some(ERA.into()),
            max_devices: Some(16),
        }
    }

    fn ring(&self, from: Uuid, update: RingUpdate) {
        self.event(GroupEvent::Ring { group: self.group.clone(), ring_id: 0x55, sender: from, update });
    }
}

#[test]
fn call_ids_from_eras_as_ringrtc() {
    assert_eq!(call_id_from_era("8877665544332211"), 0x8877665544332211);
    assert_eq!(call_id_from_era("0000000000000000"), u64::MAX, "0 is taken as -1");
    let odd = call_id_from_era("mesozoic");
    assert_ne!(odd, 0);
    assert_ne!(odd, call_id_from_era("8877665544332211"));
    assert_eq!(odd, call_id_from_era("mesozoic"));
}

#[test]
fn group_statuses_follow_desktop() {
    // A call that only took place, then rang, then was answered here.
    assert_eq!(transition_group(None, E::Started, true), Some(G::Generic));
    assert_eq!(transition_group(Some(G::Generic), E::Ringing, true), Some(G::Ringing));
    assert_eq!(transition_group(Some(G::Ringing), E::Accepted, true), Some(G::Accepted));
    assert_eq!(transition_group(Some(G::Ringing), E::Missed, true), Some(G::Missed));
    assert_eq!(transition_group(Some(G::Ringing), E::Declined, true), Some(G::Declined));
    // Joining without a ring; a call we start rings at the others.
    assert_eq!(transition_group(None, E::Accepted, true), Some(G::Joined));
    assert_eq!(transition_group(Some(G::Generic), E::RemoteAccepted, true), Some(G::Joined));
    assert_eq!(transition_group(None, E::Ringing, false), Some(G::OutgoingRing));
    // A call we were in stays so.
    for e in [E::Started, E::Missed, E::Hangup, E::Declined, E::Ringing] {
        assert_eq!(transition_group(Some(G::Joined), e, true), Some(G::Joined), "{e:?}");
        assert_eq!(transition_group(Some(G::Accepted), e, true), Some(G::Accepted), "{e:?}");
    }
    // Group calls do not take "not accepted" from other devices (Desktop).
    assert_eq!(transition_group(Some(G::Ringing), E::RemoteNotAccepted, true), None);
    // A started call does not undo a known status.
    assert_eq!(transition_group(Some(G::Missed), E::Started, true), Some(G::Missed));
}

#[test]
fn starting_a_group_call_joins_rings_and_reports_participants() {
    run(async {
        let g = Groups::new().await;
        let (me, bob) = (g.f.me, g.f.bob);
        let r = super::start(&g.f.core, &json!({"thread": g.thread, "video": true})).unwrap();
        assert_eq!(r["call_id"], "0", "the call id comes with the era");
        assert_eq!(
            g.engine.take(),
            vec!["mic true", "video true", "create 32 levels=200", "connect 5", "join 5", "ring 5"],
            "a new call in a small group rings"
        );
        let s = g.states().remove(0);
        assert_eq!((s["state"].as_str(), s["group"].as_bool(), s["direction"].as_str()), (Some("connecting"), Some(true), Some("outgoing")));
        assert_eq!(s["thread"], g.thread.as_str());
        assert_eq!(s["local_video"], true);
        assert!(super::start(&g.f.core, &json!({"thread": g.f.bob_thread()})).unwrap_err().to_string().starts_with("busy"));

        // RingRTC asks for proof and members.
        g.event(GroupEvent::NeedsProof { client: 5 });
        g.event(GroupEvent::NeedsMembers { client: 5 });
        g.settle().await;
        assert_eq!(g.engine.take(), vec!["members 5 n=3 distinct=3", "proof 5 token"]);

        g.event(GroupEvent::Connection { client: 5, state: Connection::Connected });
        g.event(GroupEvent::Join { client: 5, state: Join::Joined(16) });
        let s = g.states().pop().unwrap();
        assert_eq!((s["state"].as_str(), s["local_demux_id"].as_u64()), (Some("connected"), Some(16)));
        assert!(s["connected_at"].as_i64().unwrap() > 0);
        assert!(g.calls().is_empty(), "no history before the era is known");

        // The SFU names the era: the call gets its id, its message, and the group learns that we joined.
        g.event(GroupEvent::Peek { client: 5, peek: g.peek(me, &[(16, me)]) });
        let call_id = call_id_from_era(ERA).to_string();
        let s = g.states().pop().unwrap();
        assert_eq!((s["call_id"].as_str(), s["count"].as_u64()), (Some(call_id.as_str()), Some(1)));
        let t = g.thread();
        assert_eq!(t["group_call"]["call_id"], call_id.as_str());
        assert_eq!((t["group_call"]["joined"].as_bool(), t["group_call"]["count"].as_u64()), (Some(true), Some(1)));
        assert_eq!(t["group_call"]["creator"], me.to_string());
        let calls = g.calls();
        assert_eq!(calls.len(), 1);
        let c = &calls[0]["call"];
        assert_eq!((c["group"].as_bool(), c["outcome"].as_str(), c["direction"].as_str()), (Some(true), Some("accepted"), Some("outgoing")));
        assert_eq!(c["creator"], me.to_string());
        assert_eq!(calls[0]["thread"], g.thread.as_str());
        assert_eq!(g.sent(), vec![format!("token {}", g.thread), format!("update {} {ERA}", g.thread)]);
        let events = g.call_events();
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!((events[0].r#type(), events[0].event()), (call_event::Type::GroupCall, call_event::Event::Accepted));
        assert_eq!(events[0].direction(), call_event::Direction::Outgoing);
        assert_eq!(events[0].conversation_id.as_deref(), Some(g.group.as_slice()));

        // Bob joins: a participant, video asked in the default size.
        let bob_device = RemoteDevice {
            demux_id: 32,
            aci: Some(bob),
            audio_muted: None,
            video_muted: Some(false),
            presenting: None,
            added_ms: 5,
            speaker_ms: 0,
        };
        g.event(GroupEvent::Devices { client: 5, devices: vec![bob_device.clone()] });
        assert_eq!(g.engine.take(), vec!["video sizes 5 32:640x480 speaker=480"]);
        let p = g.states().pop().unwrap()["participants"][0].clone();
        assert_eq!((p["demux_id"].as_u64(), p["aci"].as_str()), (Some(32), Some(bob.to_string().as_str())));
        assert_eq!((p["audio"].as_bool(), p["video"].as_bool(), p["speaking"].as_bool()), (Some(true), Some(true), Some(false)));
        g.event(GroupEvent::Levels { client: 5, own: 0, levels: vec![(32, 9000)] });
        assert_eq!(g.states().pop().unwrap()["participants"][0]["speaking"], true);
        g.event(GroupEvent::Levels { client: 5, own: 0, levels: vec![(32, 9000)] });
        assert!(g.states().is_empty(), "no event while nothing changes");

        // The interface asks for its own sizes; the core no longer does.
        super::group::video_request(&g.f.core, &json!({"call_id": call_id, "requests": [{"demux_id": 32, "width": 200, "height": 150}]})).unwrap();
        assert_eq!(g.engine.take(), vec!["video sizes 5 32:200x150 speaker=150"]);
        g.event(GroupEvent::Devices { client: 5, devices: vec![bob_device] });
        assert!(g.engine.take().is_empty());
        g.states();

        super::set(&g.f.core, &json!({"call_id": call_id, "mic": false})).unwrap();
        assert_eq!(g.engine.take(), vec!["mic false"]);
        assert_eq!(g.states().pop().unwrap()["mic"], false);
        assert_eq!(g.f.core.calls.shared.get()["group"], true, "call_active knows the group call");

        // Leaving: RingRTC ends the call, the client goes, the group learns it.
        super::hangup(&g.f.core, &json!({"call_id": call_id})).unwrap();
        assert_eq!(g.engine.take(), vec!["disconnect 5"]);
        g.states();
        // RingRTC's states on the way out are not shown: the next state is the end.
        g.event(GroupEvent::Join { client: 5, state: Join::NotJoined });
        g.event(GroupEvent::Connection { client: 5, state: Connection::NotConnected });
        g.event(GroupEvent::Ended { client: 5, reason: GroupEnd::Left });
        let states = g.states();
        assert_eq!(states.len(), 1, "{states:?}");
        assert_eq!((states[0]["state"].as_str(), states[0]["reason"].as_str()), (Some("ended"), Some("hangup_local")));
        assert_eq!(g.engine.take(), vec!["delete 5"]);
        assert_eq!(g.f.core.calls.shared.get(), Value::Null);
        assert_eq!(g.calls()[0]["call"]["outcome"], "accepted");
        assert_eq!(g.calls().len(), 1, "one entry per call");
        g.settle().await;
        let sent = g.sent();
        assert_eq!(sent[0], format!("update {} {ERA}", g.thread), "{sent:?}");
    });
}

#[test]
fn a_ring_rings_and_is_accepted_or_declined() {
    run(async {
        let g = Groups::new().await;
        let bob = g.f.bob;
        let call_id = 0x55u64.to_string();
        g.ring(bob, RingUpdate::Requested);
        let s = g.states().pop().unwrap();
        assert_eq!((s["state"].as_str(), s["direction"].as_str(), s["ringer"].as_str()), (Some("incoming"), Some("incoming"), Some(bob.to_string().as_str())));
        assert_eq!(s["call_id"], call_id.as_str());
        let calls = g.calls();
        assert_eq!((calls[0]["call"]["outcome"].as_str(), calls[0]["call"]["direction"].as_str()), (Some("missed"), Some("incoming")));
        assert_eq!(calls[0]["author"], bob.to_string(), "the ringer");

        super::accept(&g.f.core, &json!({"call_id": call_id, "video": false})).unwrap();
        assert_eq!(g.engine.take(), vec!["mic true", "video false", "create 32 levels=200", "connect 5", "join 5"], "an answered ring does not ring again");
        assert_eq!(g.states().pop().unwrap()["state"], "connecting");
        g.event(GroupEvent::Connection { client: 5, state: Connection::Connected });
        g.event(GroupEvent::Join { client: 5, state: Join::Joined(48) });
        assert_eq!(g.calls()[0]["call"]["outcome"], "accepted");
        assert_eq!(g.call_events().last().unwrap().event(), call_event::Event::Accepted);
    });
    run(async {
        let g = Groups::new().await;
        g.ring(g.f.bob, RingUpdate::Requested);
        g.states();
        super::decline(&g.f.core, &json!({"call_id": 0x55u64.to_string()})).unwrap();
        assert_eq!(g.engine.take(), vec!["cancel ring 32 85 Some(Declined)"]);
        let s = g.states().pop().unwrap();
        assert_eq!((s["state"].as_str(), s["reason"].as_str()), (Some("ended"), Some("declined_local")));
        assert_eq!(g.calls()[0]["call"]["outcome"], "declined");
        assert_eq!(g.call_events().last().unwrap().event(), call_event::Event::NotAccepted);
        // The ringer gives up later: still declined, and the ring does not come back.
        g.ring(g.f.bob, RingUpdate::CancelledByRinger);
        assert_eq!(g.calls()[0]["call"]["outcome"], "declined");
        g.ring(g.f.bob, RingUpdate::Requested);
        assert!(g.states().is_empty());
    });
}

#[test]
fn rings_end_elsewhere_or_by_the_ringer() {
    run(async {
        let g = Groups::new().await;
        g.ring(g.f.bob, RingUpdate::Requested);
        g.states();
        // The answer of another device of ours comes from our own account; Bob stays the one who rang.
        g.ring(g.f.me, RingUpdate::AcceptedElsewhere);
        assert_eq!(g.states().pop().unwrap()["reason"], "accepted_elsewhere");
        let call = g.calls()[0]["call"].clone();
        assert_eq!((call["outcome"].as_str(), call["direction"].as_str()), (Some("accepted"), Some("incoming")));
        assert_eq!(call["creator"], g.f.bob.to_string());
        // That device tells our others itself.
        assert!(g.call_events().is_empty());

        // A ring whose end came first never rings; declined on another device, it is declined here too.
        let g2 = Groups::new().await;
        g2.ring(g2.f.me, RingUpdate::DeclinedElsewhere);
        g2.ring(g2.f.bob, RingUpdate::Requested);
        assert!(g2.states().is_empty());
        assert_eq!(g2.engine.take(), vec!["cancel ring 32 85 None"]);
        assert_eq!(g2.calls()[0]["call"]["outcome"], "declined");
        assert!(g2.call_events().is_empty());
    });
    run(async {
        let g = Groups::new().await;
        g.ring(g.f.bob, RingUpdate::Requested);
        g.states();
        g.ring(g.f.bob, RingUpdate::CancelledByRinger);
        assert_eq!(g.states().pop().unwrap()["reason"], "missed");
        assert_eq!(g.calls()[0]["call"]["outcome"], "missed");
    });
}

#[test]
fn an_accepted_ring_that_cannot_join_ends() {
    run(async {
        let g = Groups::new().await;
        g.ring(g.f.bob, RingUpdate::Requested);
        g.states();
        g.engine.1.set(true);
        assert!(super::accept(&g.f.core, &json!({"call_id": 0x55u64.to_string(), "video": false})).is_err());
        let s = g.states().pop().expect("the ring ends where it was shown");
        assert_eq!((s["state"].as_str(), s["reason"].as_str()), (Some("ended"), Some("failed")));
        assert!(!g.f.core.calls.busy());
        // A start that fails before it was shown is only an error.
        assert!(super::start(&g.f.core, &json!({"thread": g.thread, "ring": false})).is_err());
        assert!(g.states().is_empty());
        assert!(!g.f.core.calls.busy());
    });
}

#[test]
fn only_the_ringer_calls_a_ring_off_and_our_own_rings_do_not_ring() {
    run(async {
        let g = Groups::new().await;
        g.ring(g.f.me, RingUpdate::Requested);
        assert!(g.states().is_empty(), "a ring of our own account");
        g.ring(g.f.bob, RingUpdate::Requested);
        g.states();
        g.ring(g.carol, RingUpdate::CancelledByRinger);
        assert!(g.states().is_empty(), "Carol did not ring");
        assert!(g.f.core.calls.busy());
        g.ring(g.f.bob, RingUpdate::CancelledByRinger);
        assert_eq!(g.states().pop().unwrap()["reason"], "missed");
    });
}

#[test]
fn a_call_while_a_group_call_rings_is_busy() {
    run(async {
        let g = Groups::new().await;
        g.ring(g.f.bob, RingUpdate::Requested);
        g.states();
        g.f.core.db.borrow().upsert_contact(&g.carol.to_string(), "Carol", "", "", "").unwrap();
        let offer = super::signaling::to_proto(9, &super::signaling::Signal::Offer { video: false, opaque: vec![1] }, None);
        let content = g.f.content(g.carol, crate::timeline::now_ms() as u64, ContentBody::CallMessage(offer));
        crate::receive::ingest(&g.f.core, &content).await.unwrap();
        let sent = std::mem::take(&mut *g.f.core.calls.sent.borrow_mut());
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0].0.as_str(), sent[0].1, &sent[0].3), (g.carol.to_string().as_str(), 9, &super::signaling::Signal::Busy));
        assert!(g.states().is_empty(), "the group call goes on ringing");
        let missed = g.calls().into_iter().find(|c| c["call"]["call_id"] == "9").expect("in the history");
        assert_eq!(missed["call"]["outcome"], "missed");
    });
}

#[test]
fn rings_follow_the_rules() {
    run(async {
        // Busy: the ring is answered busy, nothing rings, the history knows the call.
        let g = Groups::new().await;
        super::start(&g.f.core, &json!({"thread": g.thread, "ring": false})).unwrap();
        g.engine.take();
        g.states();
        g.ring(g.carol, RingUpdate::Requested);
        assert_eq!(g.engine.take(), vec!["cancel ring 32 85 Some(Busy)"]);
        assert!(g.states().is_empty());
        assert_eq!(g.calls()[0]["call"]["outcome"], "started");
    });
    run(async {
        // A ringer who is no member, a blocked group, a group we left: ignored.
        let g = Groups::new().await;
        g.ring(Uuid::new_v4(), RingUpdate::Requested);
        assert!(g.states().is_empty());
        g.f.core.db.borrow().set_thread_field(&g.thread, ThreadField::Blocked, 1i64.into()).unwrap();
        g.ring(g.f.bob, RingUpdate::Requested);
        assert!(g.states().is_empty());
        assert!(g.calls().is_empty());
        assert!(super::start(&g.f.core, &json!({"thread": g.thread})).unwrap_err().to_string().starts_with("blocked"));
        g.f.core.db.borrow().set_thread_field(&g.thread, ThreadField::Blocked, 0i64.into()).unwrap();
        g.f.core.db.borrow().set_thread_field(&g.thread, ThreadField::Left, 1i64.into()).unwrap();
        g.ring(g.f.bob, RingUpdate::Requested);
        assert!(g.states().is_empty());
        assert!(super::start(&g.f.core, &json!({"thread": g.thread})).unwrap_err().to_string().starts_with("not_member"));
    });
    run(async {
        // A muted group: silent, the call is in the history as started.
        let g = Groups::new().await;
        g.f.core.db.borrow().set_thread_field(&g.thread, ThreadField::Muted, (-1i64).into()).unwrap();
        g.ring(g.f.bob, RingUpdate::Requested);
        assert!(g.states().is_empty());
        assert_eq!(g.calls()[0]["call"]["outcome"], "started");
    });
    run(async {
        // Only admins may send: a member's ring and call update count for nothing, an admin's ring rings.
        let g = Groups::new().await;
        g.f.core.db.borrow().set_thread_field(&g.thread, ThreadField::AnnouncementsOnly, 1i64.into()).unwrap();
        g.ring(g.f.bob, RingUpdate::Requested);
        assert!(g.states().is_empty());
        assert!(g.calls().is_empty());
        super::group::update_message(&g.f.core, &g.thread, &g.carol.to_string(), 1000, Some(ERA));
        assert!(g.calls().is_empty());
        let members = json!([{"aci": g.f.me.to_string(), "role": "admin"}, {"aci": g.f.bob.to_string(), "role": "admin"}]);
        g.f.core.db.borrow().set_thread_field(&g.thread, ThreadField::Members, members.to_string().into()).unwrap();
        g.ring(g.f.bob, RingUpdate::Requested);
        assert_eq!(g.states().pop().unwrap()["state"], "incoming");
        // Our own update (from another device of ours) makes no call entry either.
        let g2 = Groups::new().await;
        super::group::update_message(&g2.f.core, &g2.thread, &g2.f.me.to_string(), 1000, Some(ERA));
        assert!(g2.calls().is_empty());
    });
}

#[test]
fn a_call_update_makes_one_call_message_and_peeks_show_who_is_in_it() {
    run(async {
        let g = Groups::new().await;
        let (bob, carol) = (g.f.bob, g.carol);
        let now = crate::timeline::now_ms() as u64;
        let dm = DataMessage {
            timestamp: Some(now),
            group_v2: Some(GroupContextV2 { master_key: Some(MK.to_vec()), revision: Some(0), group_change: None }),
            group_call_update: Some(data_message::GroupCallUpdate { era_id: Some(ERA.into()) }),
            ..Default::default()
        };
        let content = g.f.content(bob, now, ContentBody::DataMessage(dm.clone()));
        crate::receive::ingest(&g.f.core, &content).await.unwrap();
        let messages = g.f.query(json!({"q": "messages", "thread": g.thread}));
        let messages = messages.as_array().unwrap();
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert_eq!(messages[0]["kind"], "call", "no system line any more");
        let c = &messages[0]["call"];
        assert_eq!((c["outcome"].as_str(), c["group"].as_bool(), c["creator"].as_str()), (Some("started"), Some(true), Some("")));
        assert_eq!(messages[0]["author"], bob.to_string());
        // An update makes the core look at the call after a moment (here: token only, the test has no network).
        tokio::time::sleep(Duration::from_millis(1100)).await;
        g.settle().await;
        assert_eq!(g.sent(), vec![format!("token {}", g.thread)]);
        assert!(g.engine.take()[0].starts_with("peek 1 proof=token members=3"));

        // The peek: Carol started the call, Bob and Carol are in it.
        g.f.take_events();
        super::group::take_peek(&g.f.core, &g.thread, &g.peek(carol, &[(16, carol), (32, bob), (48, bob)]), false);
        let t = g.thread();
        let gc = &t["group_call"];
        assert_eq!((gc["count"].as_u64(), gc["full"].as_bool(), gc["joined"].as_bool()), (Some(3), Some(false), Some(false)));
        assert_eq!(gc["acis"], json!([carol.to_string(), bob.to_string()]), "each person once");
        assert_eq!(gc["creator"], carol.to_string());
        let calls = g.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["call"]["creator"], carol.to_string());
        let events = g.f.take_events();
        let notify: Vec<&Value> = events.iter().filter(|e| e["ev"] == "notify").collect();
        assert_eq!(notify.len(), 1, "{events:?}");
        assert_eq!((notify[0]["kind"].as_str(), notify[0]["author"].as_str()), (Some("group_call"), Some(carol.to_string().as_str())));
        assert!(events.iter().any(|e| e["ev"] == "thread_updated"));

        // The same call again: no new notification; the call is over: no group call.
        super::group::take_peek(&g.f.core, &g.thread, &g.peek(carol, &[(16, carol)]), false);
        assert!(g.f.take_events().iter().all(|e| e["ev"] != "notify"));
        super::group::take_peek(&g.f.core, &g.thread, &Peek::default(), false);
        assert_eq!(g.thread()["group_call"], Value::Null);

        // Updates of the same call change nothing; a second device's join of it comes as a sync.
        let content = g.f.content(carol, now + 5, ContentBody::DataMessage(dm));
        crate::receive::ingest(&g.f.core, &content).await.unwrap();
        assert_eq!(g.calls().len(), 1);
    });
}

#[test]
fn group_call_events_from_other_devices() {
    run(async {
        let g = Groups::new().await;
        let call_id = call_id_from_era(ERA);
        let event = |e: call_event::Event, d: call_event::Direction| CallEvent {
            conversation_id: Some(g.group.clone()),
            call_id: Some(call_id),
            timestamp: Some(1000),
            r#type: Some(call_event::Type::GroupCall.into()),
            direction: Some(d.into()),
            event: Some(e.into()),
        };
        // Another device of ours started and joined the call.
        super::history::remote_event(&g.f.core, &event(call_event::Event::Accepted, call_event::Direction::Outgoing), 2);
        let calls = g.calls();
        assert_eq!(calls.len(), 1);
        let c = &calls[0]["call"];
        assert_eq!((c["outcome"].as_str(), c["direction"].as_str(), c["group"].as_bool()), (Some("accepted"), Some("outgoing"), Some(true)));
        assert_eq!(c["creator"], g.f.me.to_string());
        assert!(g.call_events().is_empty(), "nothing goes back");
        // Not accepted does not apply to group calls; delete removes it everywhere here.
        super::history::remote_event(&g.f.core, &event(call_event::Event::NotAccepted, call_event::Direction::Incoming), 2);
        assert_eq!(g.calls()[0]["call"]["outcome"], "accepted");
        super::history::remote_event(&g.f.core, &event(call_event::Event::Delete, call_event::Direction::Outgoing), 2);
        assert!(g.calls().is_empty());

        // Deleting a group call here tells the other devices with the group's id.
        let g = Groups::new().await;
        super::history::remote_event(&g.f.core, &event(call_event::Event::Accepted, call_event::Direction::Incoming), 2);
        super::history::delete(&g.f.core, &json!({"call_ids": [call_id.to_string()]})).unwrap();
        let e = g.call_events().pop().unwrap();
        assert_eq!((e.r#type(), e.event()), (call_event::Type::GroupCall, call_event::Event::Delete));
        assert_eq!(e.conversation_id.as_deref(), Some(g.group.as_slice()));
    });
}

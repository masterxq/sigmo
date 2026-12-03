// SPDX-License-Identifier: AGPL-3.0-or-later
//! The SFU of demo group calls. A real group call needs Signal's SFU, which RingRTC cannot do without, so in the
//! demo the engine's group call client is played here: the demo engine (`DemoEngine`) hands its 1:1 calls to the
//! real engine and answers the group commands like RingRTC with a real SFU would, with the same events (join
//! state, participants, peeks, audio levels, rings). The core above it is the code of a real account: its rules,
//! history, `thread.group_call` and `call_state` are the same. There is no sound; a participant with the camera on
//! shows the library's moving test picture in the size the interface asked for.
//!
//! Demo people take part through the demo service like real members: a call they start or join comes with a
//! `GroupCallUpdate` message, a ring as an opaque call message in a format of this demo (which only the demo
//! engine reads).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use presage::libsignal_service::content::ContentBody;
use presage::libsignal_service::proto::{data_message, DataMessage};
use presage::libsignal_service::protocol::Aci;
use presage::model::messages::Received;
use tokio::sync::mpsc::UnboundedSender;
use tracing::{debug, info};
use uuid::Uuid;

use super::Server;
use crate::calls::engine::{
    Connection, Engine, Event, GroupEnd, GroupEvent, GroupMember, IceServer, Join, Offer, Peek, RemoteDevice,
    RingCancel, RingUpdate, VideoRequest,
};
use crate::calls::group::call_id_from_era;
use crate::calls::signaling::{self, HangupKind};
use crate::timeline::now_ms;

/// Prefix of the demo's ring messages: `<prefix><group hex>:<ring id>:<update>`.
const RING_PREFIX: &[u8] = b"sigmo-demo-ring:";
/// How often the speaker changes in a demo call.
const SPEAKER_TURN: Duration = Duration::from_millis(1500);
/// After our ring, a member answers after this.
const RING_ANSWER: Duration = Duration::from_secs(3);
const MAX_DEVICES: u32 = 16;
/// The largest picture the SFU sends of a participant (4:3, as calls send video).
const PICTURE: (u32, u32) = (640, 480);

/// A device in a demo call.
#[derive(Debug, Clone)]
struct Device {
    demux_id: u32,
    aci: Aci,
    video: bool,
    added_ms: u64,
    speaker_ms: u64,
}

/// A group call on the demo SFU.
#[derive(Debug, Clone)]
struct Call {
    era: String,
    creator: Aci,
    devices: Vec<Device>,
    /// A ring of a demo person that has not ended.
    ring: Option<i64>,
}

/// Our group call client.
#[derive(Debug, Default)]
struct Client {
    group: String,
    proof: bool,
    joining: bool,
    joined: Option<u32>,
}

/// State of the demo SFU, kept by the demo service.
#[derive(Default)]
pub struct Sfu {
    events: RefCell<Option<UnboundedSender<Event>>>,
    calls: RefCell<HashMap<String, Call>>,
    clients: RefCell<HashMap<u32, Client>>,
    next_client: Cell<u32>,
    next_demux: Cell<u32>,
    started: Cell<bool>,
    /// The engine of the demo core, whose video sink shows the participants' test pictures.
    engine: RefCell<Option<Weak<dyn Engine>>>,
    /// Sizes our client asked for: demux id -> width, height.
    requested: RefCell<HashMap<u32, (u16, u16)>>,
    /// Test pictures shown: demux id -> size.
    pictures: RefCell<HashMap<u32, (u32, u32)>>,
}

impl Sfu {
    fn demux(&self) -> u32 {
        // RingRTC's demux ids are multiples of 16.
        let n = self.next_demux.get() + 16;
        self.next_demux.set(n);
        n
    }

    fn send(&self, ev: GroupEvent) {
        if let Some(tx) = self.events.borrow().as_ref() {
            let _ = tx.send(Event::Group(ev));
        }
    }

    /// The call running at start: Thomas started one in the family group, Sabine is in it.
    fn start(&self, server: &Server) {
        if self.started.replace(true) {
            return;
        }
        let (mk, era, people) = super::fixtures::running_group_call();
        let now = now_ms() as u64;
        let devices = people
            .iter()
            .enumerate()
            .map(|(i, (key, video))| Device {
                demux_id: self.demux(),
                aci: server.person_by_key(key).aci,
                video: *video,
                added_ms: now - 600_000 + i as u64 * 60_000,
                speaker_ms: 0,
            })
            .collect::<Vec<_>>();
        let creator = devices[0].aci;
        let group = crate::ids::group_id_hex(&mk);
        self.calls.borrow_mut().insert(group, Call { era: era.to_owned(), creator, devices, ring: None });
    }

    fn peek(&self, group: &str) -> Peek {
        match self.calls.borrow().get(group) {
            Some(c) => Peek {
                devices: c.devices.iter().map(|d| (d.demux_id, Some(Uuid::from(d.aci)))).collect(),
                pending: 0,
                creator: Some(Uuid::from(c.creator)),
                era: Some(c.era.clone()),
                max_devices: Some(MAX_DEVICES),
            },
            None => Peek::default(),
        }
    }

    /// Tells our joined client in `group` about the call: the others in it and the peek.
    fn update_client(&self, group: &str, me: Aci) {
        let client = self.clients.borrow().iter().find(|(_, c)| c.group == group && c.joined.is_some()).map(|(id, _)| *id);
        let Some(client) = client else { return };
        let others: Vec<RemoteDevice> = self
            .calls
            .borrow()
            .get(group)
            .map(|c| {
                c.devices
                    .iter()
                    .filter(|d| d.aci != me)
                    .map(|d| RemoteDevice {
                        demux_id: d.demux_id,
                        aci: Some(Uuid::from(d.aci)),
                        audio_muted: Some(false),
                        video_muted: Some(!d.video),
                        presenting: Some(false),
                        added_ms: d.added_ms,
                        speaker_ms: d.speaker_ms,
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.send(GroupEvent::Devices { client, devices: others });
        self.send(GroupEvent::Peek { client, peek: self.peek(group) });
        self.update_pictures(me);
    }

    /// Shows a test picture for every other device with the camera on in the call our client is in, as large as
    /// asked for (at most `PICTURE`, keeping its shape); none after leaving.
    fn update_pictures(&self, me: Aci) {
        let joined = self.clients.borrow().values().find(|c| c.joined.is_some()).map(|c| c.group.clone());
        let mut wanted = HashMap::new();
        if let Some(call) = joined.and_then(|g| self.calls.borrow().get(&g).cloned()) {
            for d in call.devices.iter().filter(|d| d.aci != me && d.video) {
                let (w, h) = self.requested.borrow().get(&d.demux_id).copied().unwrap_or((PICTURE.0 as u16, PICTURE.1 as u16));
                let scale = f64::min(1.0, f64::min(w as f64 / PICTURE.0 as f64, h as f64 / PICTURE.1 as f64));
                let size = ((PICTURE.0 as f64 * scale) as u32 & !1, (PICTURE.1 as f64 * scale) as u32 & !1);
                if size.0 > 0 && size.1 > 0 {
                    wanted.insert(d.demux_id, size);
                }
            }
        }
        let Some(engine) = self.engine.borrow().as_ref().and_then(Weak::upgrade) else { return };
        let mut shown = self.pictures.borrow_mut();
        for (demux_id, size) in shown.iter().filter(|(id, _)| !wanted.contains_key(id)).map(|(id, _)| (*id, (0, 0))).chain(
            wanted.iter().filter(|(id, size)| shown.get(id) != Some(size)).map(|(id, size)| (*id, *size)),
        ) {
            if let Err(e) = engine.video_test_remote(demux_id, size.0, size.1) {
                debug!(demux_id, error = %e, "demo SFU: no test picture");
            }
        }
        *shown = wanted;
    }

    /// Finishes joining once the client asked to join and has its membership proof.
    fn complete_join(self: &Rc<Self>, server: &Rc<Server>, client: u32) {
        let group = {
            let clients = self.clients.borrow();
            match clients.get(&client) {
                Some(c) if c.joining && c.proof && c.joined.is_none() => c.group.clone(),
                _ => return,
            }
        };
        let me = server.me();
        let demux_id = self.demux();
        {
            let mut calls = self.calls.borrow_mut();
            let call = calls.entry(group.clone()).or_insert_with(|| Call {
                era: format!("{:016x}", rand::random::<u64>() | 1),
                creator: me,
                devices: Vec::new(),
                ring: None,
            });
            call.devices.push(Device { demux_id, aci: me, video: false, added_ms: now_ms() as u64, speaker_ms: 0 });
        }
        if let Some(c) = self.clients.borrow_mut().get_mut(&client) {
            c.joining = false;
            c.joined = Some(demux_id);
        }
        info!(client, "demo SFU: joined");
        self.send(GroupEvent::Connection { client, state: Connection::Connected });
        self.send(GroupEvent::Join { client, state: Join::Joined(demux_id) });
        self.update_client(&group, me);
        self.speakers(server, client);
    }

    /// While the client is in the call, the speaker changes among the others.
    fn speakers(self: &Rc<Self>, server: &Rc<Server>, client: u32) {
        let (sfu, server) = (Rc::downgrade(self), Rc::downgrade(server));
        tokio::task::spawn_local(async move {
            let mut turn = 0usize;
            loop {
                tokio::time::sleep(SPEAKER_TURN).await;
                let (Some(sfu), Some(server)) = (sfu.upgrade(), server.upgrade()) else { break };
                let group = match sfu.clients.borrow().get(&client) {
                    Some(Client { joined: Some(_), group, .. }) => group.clone(),
                    _ => break,
                };
                let me = server.me();
                let speaker = {
                    let mut calls = sfu.calls.borrow_mut();
                    let Some(call) = calls.get_mut(&group) else { continue };
                    let mut others: Vec<&mut Device> = call.devices.iter_mut().filter(|d| d.aci != me).collect();
                    if others.is_empty() {
                        continue;
                    }
                    let n = others.len();
                    let d = &mut others[turn % n];
                    d.speaker_ms = now_ms() as u64;
                    d.demux_id
                };
                turn += 1;
                sfu.update_client(&group, me);
                sfu.send(GroupEvent::Levels { client, own: 0, levels: vec![(speaker, 9000)] });
            }
        });
    }
}

/// The engine of a demo core: 1:1 calls go to the real engine, group calls to the demo SFU.
pub struct DemoEngine {
    inner: Rc<dyn Engine>,
    server: Weak<Server>,
}

/// Wraps the engine of a demo core; the demo SFU's events go to `events`, like the engine's.
pub fn wrap(server: &Rc<Server>, inner: Box<dyn Engine>, events: UnboundedSender<Event>) -> Box<dyn Engine> {
    let inner: Rc<dyn Engine> = inner.into();
    *server.group_calls.events.borrow_mut() = Some(events);
    *server.group_calls.engine.borrow_mut() = Some(Rc::downgrade(&inner));
    server.group_calls.start(server);
    Box::new(DemoEngine { inner, server: Rc::downgrade(server) })
}

impl DemoEngine {
    fn server(&self) -> Result<Rc<Server>> {
        self.server.upgrade().ok_or_else(|| anyhow!("demo service gone"))
    }

    fn sfu(&self) -> Result<(Rc<Server>, Rc<Sfu>)> {
        let server = self.server()?;
        let sfu = server.group_calls.clone();
        Ok((server, sfu))
    }
}

impl Engine for DemoEngine {
    fn start(&self, peer: &str, video: bool, local_device: u32) -> Result<u64> {
        self.inner.start(peer, video, local_device)
    }
    fn proceed(&self, call_id: u64, ice: Vec<IceServer>, low_data: bool, relay_only: bool) -> Result<()> {
        self.inner.proceed(call_id, ice, low_data, relay_only)
    }
    fn accept(&self, call_id: u64) -> Result<()> {
        self.inner.accept(call_id)
    }
    fn hangup(&self) -> Result<()> {
        self.inner.hangup()
    }
    fn set_mic(&self, on: bool) -> Result<()> {
        self.inner.set_mic(on)
    }
    fn set_video(&self, on: bool) -> Result<()> {
        self.inner.set_video(on)
    }
    fn set_low_data(&self, low: bool) -> Result<()> {
        self.inner.set_low_data(low)
    }
    fn received_offer(&self, peer: &str, call_id: u64, offer: Offer) -> Result<()> {
        self.inner.received_offer(peer, call_id, offer)
    }
    fn received_answer(&self, peer: &str, call_id: u64, sender_device: u32, opaque: Vec<u8>, sender_identity: Vec<u8>, receiver_identity: Vec<u8>) -> Result<()> {
        self.inner.received_answer(peer, call_id, sender_device, opaque, sender_identity, receiver_identity)
    }
    fn received_ice(&self, peer: &str, call_id: u64, sender_device: u32, candidates: Vec<Vec<u8>>) -> Result<()> {
        self.inner.received_ice(peer, call_id, sender_device, candidates)
    }
    fn received_hangup(&self, peer: &str, call_id: u64, sender_device: u32, hangup: HangupKind) -> Result<()> {
        self.inner.received_hangup(peer, call_id, sender_device, hangup)
    }
    fn received_busy(&self, peer: &str, call_id: u64, sender_device: u32) -> Result<()> {
        self.inner.received_busy(peer, call_id, sender_device)
    }
    fn message_sent(&self, call_id: u64, ok: bool) -> Result<()> {
        self.inner.message_sent(call_id, ok)
    }

    fn received_call_message(&self, sender: Uuid, sender_device: u32, local_device: u32, message: Vec<u8>, age: Duration) -> Result<()> {
        let Some(ring) = message.strip_prefix(RING_PREFIX) else {
            return self.inner.received_call_message(sender, sender_device, local_device, message, age);
        };
        let (_, sfu) = self.sfu()?;
        let text = String::from_utf8_lossy(ring);
        let mut parts = text.split(':');
        let (Some(group), Some(ring_id), Some(update)) = (parts.next(), parts.next(), parts.next()) else {
            bail!("malformed demo ring");
        };
        let update = match update {
            "requested" => RingUpdate::Requested,
            _ => RingUpdate::CancelledByRinger,
        };
        sfu.send(GroupEvent::Ring { group: hex::decode(group)?, ring_id: ring_id.parse()?, sender, update });
        Ok(())
    }

    fn http_response(&self, _request_id: u32, _response: Option<(u16, Vec<u8>)>) -> Result<()> {
        Ok(())
    }

    fn group_peek(&self, request_id: u32, _sfu_url: &str, proof: Vec<u8>, _members: Vec<GroupMember>) -> Result<()> {
        let (_, sfu) = self.sfu()?;
        // The demo's membership proof names the group (`Net::group_call_token`).
        let group = String::from_utf8_lossy(&proof).strip_prefix("demo:").map(str::to_owned).ok_or_else(|| anyhow!("not a demo proof"))?;
        sfu.send(GroupEvent::PeekResult { request_id, result: Ok(sfu.peek(&group)) });
        Ok(())
    }

    fn group_create(&self, group_id: &[u8], _sfu_url: &str, _levels_ms: u32) -> Result<u32> {
        let (_, sfu) = self.sfu()?;
        let id = sfu.next_client.get() + 1;
        sfu.next_client.set(id);
        sfu.clients.borrow_mut().insert(id, Client { group: hex::encode(group_id), ..Default::default() });
        Ok(id)
    }

    fn group_connect(&self, client: u32) -> Result<()> {
        let (_, sfu) = self.sfu()?;
        if !sfu.clients.borrow().contains_key(&client) {
            bail!("not_found");
        }
        sfu.send(GroupEvent::Connection { client, state: Connection::Connecting });
        sfu.send(GroupEvent::NeedsProof { client });
        sfu.send(GroupEvent::NeedsMembers { client });
        Ok(())
    }

    fn group_join(&self, client: u32) -> Result<()> {
        let (server, sfu) = self.sfu()?;
        match sfu.clients.borrow_mut().get_mut(&client) {
            Some(c) => c.joining = true,
            None => bail!("not_found"),
        }
        sfu.send(GroupEvent::Join { client, state: Join::Joining });
        sfu.complete_join(&server, client);
        Ok(())
    }

    fn group_disconnect(&self, client: u32) -> Result<()> {
        let (server, sfu) = self.sfu()?;
        let group = match sfu.clients.borrow_mut().get_mut(&client) {
            Some(c) => {
                c.joining = false;
                c.joined.take().map(|_| c.group.clone())
            }
            None => bail!("not_found"),
        };
        if let Some(group) = group {
            let me = server.me();
            let mut calls = sfu.calls.borrow_mut();
            if let Some(call) = calls.get_mut(&group) {
                call.devices.retain(|d| d.aci != me);
                if call.devices.is_empty() {
                    calls.remove(&group);
                }
            }
        }
        sfu.update_pictures(server.me());
        sfu.send(GroupEvent::Join { client, state: Join::NotJoined });
        sfu.send(GroupEvent::Connection { client, state: Connection::NotConnected });
        sfu.send(GroupEvent::Ended { client, reason: GroupEnd::Left });
        Ok(())
    }

    fn group_delete(&self, client: u32) -> Result<()> {
        let (_, sfu) = self.sfu()?;
        let removed = sfu.clients.borrow_mut().remove(&client);
        removed.map(|_| ()).ok_or_else(|| anyhow!("not_found"))
    }

    fn group_ring(&self, client: u32) -> Result<()> {
        let (server, sfu) = self.sfu()?;
        let group = sfu.clients.borrow().get(&client).map(|c| c.group.clone()).ok_or_else(|| anyhow!("not_found"))?;
        // A member who is not in the call answers the ring after a moment.
        let (sfu_weak, server_weak) = (Rc::downgrade(&sfu), Rc::downgrade(&server));
        tokio::task::spawn_local(async move {
            tokio::time::sleep(RING_ANSWER).await;
            let (Some(sfu), Some(server)) = (sfu_weak.upgrade(), server_weak.upgrade()) else { return };
            let me = server.me();
            let Some(answering) = server.group_members(&group).into_iter().find(|m| {
                *m != me && !sfu.calls.borrow().get(&group).is_some_and(|c| c.devices.iter().any(|d| d.aci == *m))
            }) else {
                return;
            };
            if let Err(e) = server.demo_group_call(&group, Some(answering), false, false) {
                debug!(error = %e, "demo member did not answer the ring");
            }
        });
        Ok(())
    }

    fn group_set_proof(&self, client: u32, proof: Vec<u8>) -> Result<()> {
        let (server, sfu) = self.sfu()?;
        let group = format!("demo:{}", sfu.clients.borrow().get(&client).map(|c| c.group.clone()).unwrap_or_default());
        if proof != group.as_bytes() {
            bail!("wrong membership proof");
        }
        if let Some(c) = sfu.clients.borrow_mut().get_mut(&client) {
            c.proof = true;
        }
        sfu.complete_join(&server, client);
        Ok(())
    }

    fn group_set_members(&self, _client: u32, _members: Vec<GroupMember>) -> Result<()> {
        Ok(())
    }

    fn group_request_video(&self, client: u32, requests: Vec<VideoRequest>, _speaker_height: u16) -> Result<()> {
        let (server, sfu) = self.sfu()?;
        debug!(client, requests = requests.len(), "demo SFU: video sizes");
        *sfu.requested.borrow_mut() = requests.iter().map(|r| (r.demux_id, (r.width, r.height))).collect();
        sfu.update_pictures(server.me());
        Ok(())
    }

    fn cancel_group_ring(&self, group: &[u8], ring_id: i64, reason: Option<RingCancel>) -> Result<()> {
        let (_, sfu) = self.sfu()?;
        if let Some(call) = sfu.calls.borrow_mut().get_mut(&hex::encode(group)) {
            if call.ring == Some(ring_id) {
                call.ring = None;
            }
        }
        debug!(ring_id, reason = ?reason, "demo SFU: ring cancelled");
        Ok(())
    }
}

impl Server {
    /// The ACIs of the members of the group `group` (hex id).
    fn group_members(&self, group: &str) -> Vec<Aci> {
        self.groups
            .borrow()
            .iter()
            .find(|(mk, _)| crate::ids::group_id_hex(mk) == group)
            .map(|(_, g)| g.members.iter().map(|m| m.aci).collect())
            .unwrap_or_default()
    }

    /// A message of `from` to the group (with the group context).
    fn group_message(&self, mk: &[u8; 32], from: Aci, body: impl FnOnce(&mut DataMessage)) {
        let ts = now_ms() as u64;
        let mut dm = DataMessage { timestamp: Some(ts), group_v2: Some(self.group_context(mk)), ..Default::default() };
        body(&mut dm);
        self.push(Received::Content(Box::new(self.content(from, 1, ts, dm.into()))));
    }

    /// A ring (or its end) of `from` in the group, as an opaque call message to us.
    fn group_ring_message(&self, group: &str, from: Aci, ring_id: i64, requested: bool) {
        let update = if requested { "requested" } else { "cancelled" };
        let mut data = RING_PREFIX.to_vec();
        data.extend_from_slice(format!("{group}:{ring_id}:{update}").as_bytes());
        let cm = signaling::opaque_to_proto(data, true);
        let ts = now_ms() as u64;
        self.push(Received::Content(Box::new(self.content(from, 1, ts, ContentBody::CallMessage(cm)))));
    }

    /// `demo {action:"group_call"}`: `from` (a member) starts a call in the group or joins the running one; with
    /// `ring` a new call rings here.
    pub(crate) fn demo_group_call(&self, group: &str, from: Option<Aci>, ring: bool, video: bool) -> Result<()> {
        let mk = self.group_key(&format!("g:{group}"))?;
        let me = self.me();
        let from = match from {
            Some(f) => f,
            None => self.group_members(group).into_iter().find(|a| *a != me).ok_or_else(|| anyhow!("no member"))?,
        };
        let sfu = &self.group_calls;
        sfu.start(self);
        let (era, ring_id) = {
            let mut calls = sfu.calls.borrow_mut();
            let new = !calls.contains_key(group);
            let call = calls.entry(group.to_owned()).or_insert_with(|| Call {
                era: format!("{:016x}", rand::random::<u64>() | 1),
                creator: from,
                devices: Vec::new(),
                ring: None,
            });
            if !call.devices.iter().any(|d| d.aci == from) {
                call.devices.push(Device { demux_id: sfu.demux(), aci: from, video, added_ms: now_ms() as u64, speaker_ms: 0 });
            }
            let ring_id = (ring && new).then(|| call_id_from_era(&call.era) as i64);
            if ring_id.is_some() {
                call.ring = ring_id;
            }
            (call.era.clone(), ring_id)
        };
        info!(group = %group, ring = ring_id.is_some(), "demo group call");
        self.group_message(&mk, from, |dm| {
            dm.group_call_update = Some(data_message::GroupCallUpdate { era_id: Some(era.clone()) })
        });
        if let Some(ring_id) = ring_id {
            self.group_ring_message(group, from, ring_id, true);
        }
        sfu.update_client(group, me);
        Ok(())
    }

    /// `demo {action:"group_call_end"}`: every demo person leaves the group's call.
    pub(crate) fn demo_group_call_end(&self, group: &str) -> Result<()> {
        let mk = self.group_key(&format!("g:{group}"))?;
        let me = self.me();
        let sfu = &self.group_calls;
        sfu.start(self);
        let call = {
            let mut calls = sfu.calls.borrow_mut();
            let call = calls.get_mut(group).ok_or_else(|| anyhow!("not_found"))?;
            let before = call.clone();
            call.devices.retain(|d| d.aci == me);
            call.ring = None;
            if call.devices.is_empty() {
                calls.remove(group);
            }
            before
        };
        if let Some(ring_id) = call.ring {
            self.group_ring_message(group, call.creator, ring_id, false);
        }
        if let Some(last) = call.devices.iter().find(|d| d.aci != me) {
            self.group_message(&mk, last.aci, |dm| {
                dm.group_call_update = Some(data_message::GroupCallUpdate { era_id: Some(call.era.clone()) })
            });
        }
        sfu.update_client(group, me);
        Ok(())
    }
}

/// The membership proof of the demo: names the group, so that the demo SFU knows the call of a peek.
pub fn token(mk: &[u8; 32]) -> Vec<u8> {
    format!("demo:{}", crate::ids::group_id_hex(mk)).into_bytes()
}

/// Group id (hex) of a demo action's thread.
pub(crate) fn group_of(thread: &str) -> Result<String> {
    thread.strip_prefix("g:").filter(|g| g.len() == 64).map(str::to_owned).ok_or_else(|| anyhow!("not_supported"))
}

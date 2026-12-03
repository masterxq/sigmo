// SPDX-License-Identifier: AGPL-3.0-or-later
//! Group calls through Signal's SFU (docs/schnittstelle.md "Gruppenanrufe"). RingRTC's group call client in the
//! engine talks to the SFU; the core gives it what only the account has (membership proof from the group server,
//! the member list, the HTTP requests through the service's HTTP stack), carries its messages (rings, media keys)
//! over the normal sending path, applies the rules before a ring rings, keeps `thread.group_call` and the call
//! history, and reports the call as `call_state` with the group fields.
//!
//! The flow follows Signal Desktop (`ts/services/calling.preload.ts`: `connectGroupCall`, `peekGroupCall`,
//! `#handleGroupCallRingUpdate`, `updateCallHistoryForGroupCallOnPeek`; https://github.com/signalapp/Signal-Desktop,
//! AGPL-3.0-only). A group call counts like a 1:1 call: at most one call at a time.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use presage::libsignal_service::content::ContentBody;
use presage::libsignal_service::proto::data_message;
use presage::libsignal_service::protocol::{Aci, ServiceId};
use presage::libsignal_service::zkgroup::groups::{GroupMasterKey, GroupSecretParams};
use presage::libsignal_service::zkgroup;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tracing::{debug, info, warn};
use uuid::Uuid;

use super::engine::{
    Connection, Engine, GroupEnd, GroupEvent, GroupMember, HttpRequest, Join, Peek, RemoteDevice, RingCancel,
    RingUpdate, VideoRequest,
};
use super::history::{self, Event as HistoryEvent, GroupCall};
use crate::core::Core;
use crate::timeline::{now_ms, ThreadField};

/// A new call rings at the others when the group has at most this many members (Signal's `maxGroupCallRingSize`).
const MAX_RING_SIZE: usize = 16;
/// Interval of the audio levels of a group call, which tell who speaks.
const LEVELS_MS: u32 = 200;
/// A participant speaks while their level is above this (of 32767), and for a moment after.
const SPEAKING_LEVEL: u16 = 1500;
const SPEAKING_HOLD_MS: i64 = 500;
/// A `GroupCallUpdate` older than this does not make the core look at the call: a peek starts the call engine,
/// which should not happen for calls long over (after a long time offline); the chat peeks when opened. Desktop,
/// which always has its engine, peeks at every update.
const FRESH_UPDATE_MS: i64 = 60 * 60 * 1000;
/// A peek right after a message about the call may still show the old state (Desktop waits as long).
const PEEK_DELAY: Duration = Duration::from_secs(1);
/// Ended rings are remembered this long (Desktop), under this key of the database.
const ENDED_RING_MS: i64 = 30 * 60 * 1000;
const ENDED_RINGS: &str = "group_rings_ended";
/// Video asked of each participant until the interface tells the sizes it shows (`call_video_request`).
const DEFAULT_VIDEO: (u16, u16) = (640, 480);
const DEFAULT_VIDEO_MANY: (u16, u16) = (320, 240);
/// A peek that has no answer after this has failed.
const PEEK_TIMEOUT: Duration = Duration::from_secs(30);

/// RingRTC's call id of a group call from its era (`RingId::from_era_id` as unsigned, as `callIdFromEra` of
/// RingRTC's electron.rs, AGPL-3.0-only): 16 hex digits are the id (0 counts as -1), any other era the first 8
/// bytes of its SHA-256, little endian.
pub fn call_id_from_era(era: &str) -> u64 {
    if era.len() == 16 {
        if let Ok(i) = u64::from_str_radix(era, 16) {
            return if i == 0 { u64::MAX } else { i };
        }
    }
    let hash = Sha256::digest(era.as_bytes());
    let mut first = [0u8; 8];
    first.copy_from_slice(&hash[..8]);
    i64::from_le_bytes(first) as u64
}

/// Group calls of the core thread.
#[derive(Default)]
pub struct State {
    active: RefCell<Option<Active>>,
    /// Peeks without a group call client, by request id.
    peeks: RefCell<HashMap<u32, tokio::sync::oneshot::Sender<std::result::Result<Peek, u16>>>>,
    next_request: Cell<u32>,
    /// Groups with a peek under way, and whether another one was asked for meanwhile (it follows).
    peeking: RefCell<HashMap<String, bool>>,
    /// What unit tests without the demo service would have sent or fetched (they never reach the network).
    #[cfg(test)]
    pub(crate) test_log: RefCell<Vec<String>>,
}

/// Unit tests run on an account without network (no demo service): what would go out is recorded instead.
#[cfg(test)]
fn offline(core: &Core, what: impl FnOnce() -> String) -> bool {
    if core.demo.is_some() {
        return false;
    }
    core.calls.group.test_log.borrow_mut().push(what());
    true
}

#[cfg(not(test))]
fn offline(_: &Core, _: impl FnOnce() -> String) -> bool {
    false
}

/// The membership proof of the group of `thread` (the group server's group call token).
async fn token(core: &Rc<Core>, thread: &str) -> Result<Vec<u8>> {
    if offline(core, || format!("token {thread}")) {
        return Ok(b"token".to_vec());
    }
    core.net()?.group_call_token(&master_key(core, thread)?).await
}

impl State {
    /// Whether a group call is active (joined, joining or ringing here).
    pub fn busy(&self) -> bool {
        self.active.borrow().is_some()
    }

    /// Whether a group call is in progress here (not only ringing): its client.
    pub fn client_in_call(&self) -> Option<u32> {
        self.active.borrow().as_ref().filter(|a| a.state != "incoming").and_then(|a| a.client)
    }

    /// Whether `call_id` is the active group call.
    pub fn has(&self, call_id: u64) -> bool {
        self.active.borrow().as_ref().is_some_and(|a| a.call_id == call_id)
    }
}

/// A device in the call.
#[derive(Debug, Clone)]
struct Participant {
    demux_id: u32,
    aci: String,
    audio: bool,
    video: bool,
    presenting: bool,
    speaker_at: i64,
    added_at: i64,
    speaking_until: i64,
}

/// The group call in progress (or ringing here).
#[derive(Debug)]
struct Active {
    thread: String,
    /// Group id (hex).
    group: String,
    /// RingRTC's group call client, once joining began.
    client: Option<u32>,
    /// From the era once known (0 before), from the ring id for a ring.
    call_id: u64,
    era: Option<String>,
    creator: Option<String>,
    /// Ring id and ringer of a ring here.
    ring: Option<(i64, String)>,
    incoming: bool,
    video: bool,
    state: &'static str,
    reason: &'static str,
    mic: bool,
    local_video: bool,
    connection: Connection,
    joined: bool,
    connected_at: i64,
    local_demux_id: u32,
    speaking_until: i64,
    participants: Vec<Participant>,
    count: usize,
    full: bool,
    /// We told the group that we joined (`GroupCallUpdate`), with this era.
    sent_update: Option<String>,
    /// The interface asked for the video sizes itself.
    explicit_video: bool,
    /// We leave: the state stays until the end comes.
    leaving: bool,
}

impl Active {
    fn json(&self, now: i64) -> Value {
        let participants: Vec<Value> = self
            .participants
            .iter()
            .map(|p| {
                json!({
                    "demux_id": p.demux_id,
                    "aci": p.aci,
                    "audio": p.audio,
                    "video": p.video,
                    "speaking": p.speaking_until > now,
                    "presenting": p.presenting,
                    "speaker_at": p.speaker_at,
                    "added_at": p.added_at,
                })
            })
            .collect();
        json!({
            "call_id": self.call_id.to_string(),
            "thread": self.thread,
            "direction": if self.incoming { "incoming" } else { "outgoing" },
            "video": self.video,
            "state": self.state,
            "reason": self.reason,
            "mic": self.mic,
            "local_video": self.local_video,
            "remote_video": false,
            "remote_audio": false,
            "connected_at": self.connected_at,
            "relayed": false,
            "group": true,
            "ringer": self.ring.as_ref().map(|(_, r)| r.clone()).unwrap_or_default(),
            "local_demux_id": self.local_demux_id,
            "speaking": self.speaking_until > now,
            "count": self.count,
            "full": self.full,
            "participants": participants,
        })
    }

    fn history(&self) -> GroupCall {
        GroupCall {
            call_id: self.call_id,
            group: self.group.clone(),
            creator: self.creator.clone(),
            reporter: self.ring.as_ref().map(|(_, r)| r.clone()),
            ts: now_ms(),
        }
    }
}

fn with_active<R>(core: &Core, f: impl FnOnce(&mut Active) -> R) -> Option<R> {
    core.calls.group.active.borrow_mut().as_mut().map(f)
}

fn with_client<R>(core: &Core, client: u32, f: impl FnOnce(&mut Active) -> R) -> Option<R> {
    core.calls.group.active.borrow_mut().as_mut().filter(|a| a.client == Some(client)).map(f)
}

/// Announces the active group call (`call_state`) and keeps it for `call_active`; an ended call once.
fn emit(core: &Core) {
    let v = match core.calls.group.active.borrow().as_ref() {
        Some(a) => a.json(now_ms()),
        None => return,
    };
    let ended = v["state"] == "ended";
    core.calls.shared.set((!ended).then(|| v.clone()));
    core.emit.emit("call_state", v);
}

/// Ends the active group call here: `call_state` ended with `reason`, then it is forgotten.
fn finish(core: &Core, reason: &'static str) -> Option<Active> {
    with_active(core, |a| {
        a.state = "ended";
        a.reason = reason;
    })?;
    emit(core);
    core.calls.group.active.borrow_mut().take()
}

fn group_of(thread: &str) -> Option<String> {
    thread.strip_prefix("g:").filter(|g| g.len() == 64).map(str::to_owned)
}

fn master_key(core: &Core, thread: &str) -> Result<[u8; 32]> {
    let mk = core.db.borrow().thread_master_key(thread)?.ok_or_else(|| anyhow!("not_member"))?;
    mk.as_slice().try_into().map_err(|_| anyhow!("not_member"))
}

/// The group's full members for RingRTC: ACI and the ACI encrypted with the group's secret parameters, as in the
/// group state (Desktop `getGroupCallMembers`; the encryption is deterministic).
fn members(core: &Core, thread: &str, mk: &[u8; 32]) -> Result<Vec<GroupMember>> {
    let params = GroupSecretParams::derive_from_master_key(GroupMasterKey::new(*mk));
    let acis = core.db.borrow().group_member_acis(thread)?;
    Ok(acis
        .iter()
        .filter_map(|a| Uuid::parse_str(a).ok())
        .map(|aci| GroupMember {
            aci,
            member_id: zkgroup::serialize(&params.encrypt_service_id(ServiceId::Aci(Aci::from(aci)))),
        })
        .collect())
}

/// Whether we are a full member of the group and it is not blocked; the reason otherwise.
fn usable(core: &Core, thread: &str) -> Result<()> {
    let db = core.db.borrow();
    if db.thread_master_key(thread)?.is_none() || db.group_left(thread)? {
        bail!("not_member");
    }
    if db.group_member(thread, db.self_aci())? == Some(false) {
        bail!("not_member");
    }
    if db.thread_blocked(thread)? {
        bail!("blocked");
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------- commands

/// `call_start` for a group: joins the group's call or starts one (and lets it ring, see `ring` in the interface).
pub fn start(core: &Rc<Core>, cmd: &Value, thread: &str) -> Result<Value> {
    let group = group_of(thread).ok_or_else(|| anyhow!("not_supported"))?;
    usable(core, thread)?;
    let running = core.db.borrow().group_call(thread)?;
    if running["full"] == true {
        bail!("full");
    }
    let members = core.db.borrow().group_member_acis(thread)?.len();
    let ring = cmd["ring"].as_bool().unwrap_or(running.is_null() && members <= MAX_RING_SIZE);
    let video = cmd["video"].as_bool().unwrap_or(false);
    let call_id = running["call_id"].as_str().and_then(|c| c.parse().ok()).unwrap_or(0);
    let creator = running["creator"].as_str().filter(|c| !c.is_empty()).map(str::to_owned);
    let active = new_active(thread, &group, call_id, creator, None, video);
    join(core, active, ring)
}

fn new_active(thread: &str, group: &str, call_id: u64, creator: Option<String>, ring: Option<(i64, String)>, video: bool) -> Active {
    Active {
        thread: thread.to_owned(),
        group: group.to_owned(),
        client: None,
        call_id,
        era: None,
        creator,
        incoming: ring.is_some(),
        ring,
        video,
        state: "connecting",
        reason: "",
        mic: true,
        local_video: video,
        connection: Connection::NotConnected,
        joined: false,
        connected_at: 0,
        local_demux_id: 0,
        speaking_until: 0,
        participants: Vec::new(),
        count: 0,
        full: false,
        sent_update: None,
        explicit_video: false,
        leaving: false,
    }
}

/// Creates the group call client and joins (Desktop `connectGroupCall` and `joinGroupCall`). `active` becomes the
/// active group call; when joining fails, a call the interface already knows (a ring accepted here) or one with a
/// client ends with `failed`, any other is forgotten.
fn join(core: &Rc<Core>, mut active: Active, ring: bool) -> Result<Value> {
    if core.calls.busy() && !core.calls.group.has(active.call_id) {
        bail!("busy");
    }
    let announced = active.state == "incoming";
    let (call_id, thread, video, group) = (active.call_id, active.thread.clone(), active.video, active.group.clone());
    active.state = "connecting";
    *core.calls.group.active.borrow_mut() = Some(active);
    match connect(core, &group, video) {
        Ok(client) => {
            info!(call_id, client, thread = %thread, video, ring, "joining a group call");
            if ring {
                if let Err(err) = super::engine(core).and_then(|e| e.group_ring(client)) {
                    warn!(client, error = %err, "the group call does not ring at the others");
                }
            }
            emit(core);
            Ok(json!({"call_id": call_id.to_string()}))
        }
        Err(err) => {
            warn!(call_id, error = %err, "cannot join the group call");
            if announced || with_active(core, |a| a.client.is_some()) == Some(true) {
                finish(core, "failed");
            } else {
                core.calls.group.active.borrow_mut().take();
            }
            Err(err)
        }
    }
}

/// Creates the client of the active group call, connects and joins; a client that cannot join is deleted.
fn connect(core: &Rc<Core>, group: &str, video: bool) -> Result<u32> {
    let e = super::engine(core)?;
    super::reset_media(&*e, video)?;
    let group_id = hex::decode(group)?;
    let client = e.group_create(&group_id, core.net()?.sfu_url(), LEVELS_MS)?;
    with_active(core, |a| a.client = Some(client));
    let joined = e.group_connect(client).and_then(|()| e.group_join(client));
    if let Err(err) = joined {
        let _ = e.group_delete(client);
        return Err(err);
    }
    Ok(client)
}

/// `call_accept` of a ring here: joins.
pub fn accept(core: &Rc<Core>, call_id: u64, video: bool) -> Result<Value> {
    let a = core.calls.group.active.borrow_mut().take_if(|a| a.call_id == call_id && a.state == "incoming");
    let Some(mut a) = a else { bail!("not_found") };
    a.video = video;
    a.local_video = video;
    join(core, a, false)
}

/// `call_decline` of a ring here: the ring ends here and on our other devices.
pub fn decline(core: &Rc<Core>, call_id: u64) -> Result<Value> {
    let ring = with_active(core, |a| (a.call_id == call_id && a.state == "incoming").then(|| a.ring.clone()).flatten());
    let Some(Some((ring_id, _))) = ring else { bail!("not_found") };
    let group = core.calls.group.active.borrow().as_ref().map(|a| a.group.clone()).unwrap_or_default();
    info!(call_id, "declining the group call");
    super::engine(core)?.cancel_group_ring(&hex::decode(&group)?, ring_id, Some(RingCancel::Declined))?;
    if let Some(a) = finish(core, "declined_local") {
        history::group_event(core, &a.history(), HistoryEvent::Declined, None);
    }
    Ok(json!({}))
}

/// `call_hangup`: leaves the call (the end comes from RingRTC), or declines a ring here.
pub fn hangup(core: &Rc<Core>, call_id: u64) -> Result<Value> {
    let state = with_active(core, |a| (a.call_id == call_id).then(|| (a.state, a.client))).flatten();
    match state {
        None => bail!("not_found"),
        Some(("incoming", _)) => decline(core, call_id),
        Some((_, Some(client))) => {
            info!(call_id, client, "leaving the group call");
            with_active(core, |a| a.leaving = true);
            super::engine(core)?.group_disconnect(client)?;
            Ok(json!({}))
        }
        Some((_, None)) => {
            finish(core, "hangup_local");
            Ok(json!({}))
        }
    }
}

/// `call_set` of a group call: microphone and camera, also before joining.
pub fn set(core: &Rc<Core>, call_id: u64, mic: Option<bool>, video: Option<bool>) -> Result<Value> {
    if with_active(core, |a| {
        (a.call_id == call_id).then(|| {
            if let Some(m) = mic {
                a.mic = m;
            }
            if let Some(v) = video {
                a.local_video = v;
            }
        })
    })
    .flatten()
    .is_none()
    {
        bail!("not_found");
    }
    let e = super::engine(core)?;
    if let Some(m) = mic {
        e.set_mic(m)?;
    }
    if let Some(v) = video {
        e.set_video(v)?;
    }
    emit(core);
    Ok(json!({}))
}

/// `call_video_request {call_id, requests}`: the sizes in which the interface shows the participants.
pub fn video_request(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let call_id = super::parse_call_id(cmd)?;
    let client = with_active(core, |a| {
        (a.call_id == call_id).then(|| {
            a.explicit_video = true;
            a.client
        })
    })
    .flatten()
    .flatten()
    .ok_or_else(|| anyhow!("not_found"))?;
    let requests: Vec<VideoRequest> = cmd["requests"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(VideoRequest {
                demux_id: u32::try_from(r["demux_id"].as_u64()?).ok()?,
                width: u16::try_from(r["width"].as_u64().unwrap_or(0)).unwrap_or(u16::MAX),
                height: u16::try_from(r["height"].as_u64().unwrap_or(0)).unwrap_or(u16::MAX),
            })
        })
        .collect();
    let speaker_height = requests.iter().map(|r| r.height).max().unwrap_or(0);
    super::engine(core)?.group_request_video(client, requests, speaker_height)?;
    Ok(json!({}))
}

/// `group_call_peek {thread}`: who is in the group's call; answers and stores `thread.group_call`.
pub async fn peek_command(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    core.require_registered()?;
    let thread = cmd["thread"].as_str().unwrap_or_default();
    group_of(thread).ok_or_else(|| anyhow!("not_supported"))?;
    let group_call = peek(core, thread).await?;
    Ok(json!({"group_call": group_call}))
}

/// Asks the SFU who is in the group's call (Desktop `peekGroupCall`) and takes in the answer; a call this device
/// is in is kept up to date by RingRTC itself. Returns `thread.group_call`.
pub async fn peek(core: &Rc<Core>, thread: &str) -> Result<Value> {
    if !super::available(core) {
        bail!("calls_unavailable");
    }
    usable(core, thread)?;
    let joined_here = core.calls.group.active.borrow().as_ref().is_some_and(|a| a.thread == thread && a.client.is_some());
    if joined_here {
        return Ok(core.db.borrow().group_call(thread)?);
    }
    // One peek per group at a time; asked again meanwhile, one more follows (Desktop's queue of the latest).
    if let Some(again) = core.calls.group.peeking.borrow_mut().get_mut(thread) {
        *again = true;
        return Ok(core.db.borrow().group_call(thread)?);
    }
    core.calls.group.peeking.borrow_mut().insert(thread.to_owned(), false);
    loop {
        let result = stateless_peek(core, thread).await;
        let again = {
            let mut peeking = core.calls.group.peeking.borrow_mut();
            let again = peeking.get(thread).copied().unwrap_or(false);
            if again {
                peeking.insert(thread.to_owned(), false);
            } else {
                peeking.remove(thread);
            }
            again
        };
        match result {
            Ok(peek) => take_peek(core, thread, &peek, false),
            Err(e) if !again => return Err(e),
            Err(e) => debug!(thread = %thread, error = %e, "peek failed, another follows"),
        }
        if !again {
            return Ok(core.db.borrow().group_call(thread)?);
        }
    }
}

async fn stateless_peek(core: &Rc<Core>, thread: &str) -> Result<Peek> {
    let mk = master_key(core, thread)?;
    let e = super::engine(core)?;
    let net = core.net()?;
    let proof = token(core, thread).await?;
    let members = members(core, thread, &mk)?;
    let id = core.calls.group.next_request.get().wrapping_add(1);
    core.calls.group.next_request.set(id);
    let (tx, rx) = tokio::sync::oneshot::channel();
    core.calls.group.peeks.borrow_mut().insert(id, tx);
    if let Err(err) = e.group_peek(id, net.sfu_url(), proof, members) {
        core.calls.group.peeks.borrow_mut().remove(&id);
        return Err(err);
    }
    let answer = tokio::time::timeout(PEEK_TIMEOUT, rx).await;
    core.calls.group.peeks.borrow_mut().remove(&id);
    match answer {
        Ok(Ok(Ok(peek))) => Ok(peek),
        Ok(Ok(Err(status))) => bail!("peek failed: status {status}"),
        _ => bail!("peek failed: no answer"),
    }
}

/// Peeks in the background, after a moment (errors only go to the log).
fn peek_later(core: &Rc<Core>, thread: &str) {
    let (core, thread) = (core.clone(), thread.to_owned());
    tokio::task::spawn_local(async move {
        tokio::time::sleep(PEEK_DELAY).await;
        if let Err(e) = peek(&core, &thread).await {
            debug!(thread = %thread, error = %e, "no peek at the group call");
        }
    });
}

/// Takes in what a peek showed: `thread.group_call`, the call in the history and, for a call someone else started
/// that is new here, the notification (Desktop `updateCallHistoryForGroupCallOnPeek`).
pub(crate) fn take_peek(core: &Rc<Core>, thread: &str, peek: &Peek, joined: bool) {
    let Some(group) = group_of(thread) else { return };
    let me = core.db.borrow().self_aci().to_owned();
    let call_id = peek.era.as_deref().map(call_id_from_era);
    let creator = peek.creator.map(|c| c.to_string());
    let count = peek.devices.len() + peek.pending;
    let mut acis: Vec<String> = Vec::new();
    for aci in peek.devices.iter().filter_map(|(_, a)| a.map(|a| a.to_string())) {
        if !acis.contains(&aci) {
            acis.push(aci);
        }
    }
    let full = peek.max_devices.is_some_and(|m| count >= m as usize);
    let value = match call_id {
        Some(call_id) if count > 0 => json!({
            "call_id": call_id.to_string(),
            "count": count,
            "acis": acis,
            "creator": creator.clone().unwrap_or_default(),
            "full": full,
            "joined": joined,
        }),
        _ => Value::Null,
    };
    let changed = {
        let db = core.db.borrow();
        let before = db.group_call(thread).unwrap_or(Value::Null);
        before != value
            && db
                .set_thread_field(thread, ThreadField::GroupCall, if value.is_null() { String::new() } else { value.to_string() }.into())
                .is_ok()
    };
    if changed {
        debug!(thread = %thread, count, "group call seen");
        core.emit_thread(thread);
    }
    let (Some(call_id), Some(creator)) = (call_id, creator) else { return };
    let row = core.db.borrow().call_message(&call_id.to_string()).ok().flatten();
    let new = row.as_ref().is_none_or(|r| r.call["creator"].as_str().unwrap_or_default().is_empty());
    if !new {
        return;
    }
    // Desktop `getLocalCallEventFromJoinState`.
    let event = match (creator == me, joined) {
        (true, true) => HistoryEvent::Ringing,
        (false, true) => HistoryEvent::Accepted,
        (_, false) => HistoryEvent::Started,
    };
    let call = GroupCall { call_id, group, creator: Some(creator.clone()), reporter: Some(creator.clone()), ts: now_ms() };
    history::group_event(core, &call, event, None);
    let ringing_here = core.calls.group.has(call_id);
    if creator != me && count > 0 && !joined && !ringing_here {
        notify_started(core, thread, call_id, &creator);
    }
}

/// `notify` for a group call someone else started (Desktop `#notifyForGroupCall`), not in muted chats.
fn notify_started(core: &Core, thread: &str, call_id: u64, creator: &str) {
    if crate::storage::state_unknown(core) {
        return;
    }
    let db = core.db.borrow();
    if db.thread_muted(thread, now_ms()).unwrap_or(false) {
        return;
    }
    let Ok(Some(row)) = db.call_message(&call_id.to_string()) else { return };
    let t = db.thread_json(thread).ok().flatten().unwrap_or(Value::Null);
    let sender_name = db.display_name(creator).unwrap_or_default();
    drop(db);
    info!(call_id, thread = %thread, "group call started by someone else");
    core.emit.emit(
        "notify",
        json!({
            "thread": thread,
            "message_id": row.id,
            "title": t["title"],
            "body": "",
            "mentions": [],
            "kind": "group_call",
            "author": creator,
            "sender_name": sender_name,
            "avatar": t["avatar"],
        }),
    );
}

/// A `GroupCallUpdate` in a group message: someone joined or left the call of era `era`. The core looks at the
/// call (a fresh update), and a call new here gets its message, unless the update is our own (from another device of ours) or
/// comes from someone who is no admin of a group where only admins may send (Desktop
/// `handleGroupCallUpdateMessage`).
pub fn update_message(core: &Rc<Core>, thread: &str, author: &str, ts: i64, era: Option<&str>) {
    let Some(group) = group_of(thread) else { return };
    if let Some(era) = era.filter(|e| !e.is_empty()) {
        let call = GroupCall { call_id: call_id_from_era(era), group, creator: None, reporter: Some(author.to_owned()), ts };
        let may_create = {
            let db = core.db.borrow();
            let (admins_only, admin) = db.group_admins_only(thread, author).unwrap_or_default();
            author != db.self_aci() && (!admins_only || admin)
        };
        let known = || core.db.borrow().call_message(&call.call_id.to_string()).ok().flatten().is_some();
        if may_create || known() {
            history::group_event(core, &call, HistoryEvent::Started, None);
        }
    }
    if now_ms() - ts < FRESH_UPDATE_MS && super::available(core) {
        peek_later(core, thread);
    }
}

/// The account goes away: the group call ends here.
pub fn account_gone(core: &Core, e: Option<&Rc<dyn Engine>>) {
    let client = core.calls.group.active.borrow().as_ref().and_then(|a| a.client);
    if let (Some(e), Some(client)) = (e, client) {
        let _ = e.group_disconnect(client);
        let _ = e.group_delete(client);
    }
    finish(core, "hangup_local");
    core.calls.group.peeks.borrow_mut().clear();
}

// -------------------------------------------------------------------------------------------- engine events

/// An event of the engine about group calls, on the core thread.
pub(crate) fn on_event(core: &Rc<Core>, ev: GroupEvent) {
    match ev {
        GroupEvent::SendMessage { recipient, message, urgent } => send_message(core, recipient, message, urgent),
        GroupEvent::SendToGroup { group, message, urgent, recipients } => {
            send_to_group(core, group, message, urgent, recipients)
        }
        GroupEvent::Http { request_id, request } => http(core, request_id, request),
        GroupEvent::NeedsProof { client } => provide_proof(core, client),
        GroupEvent::NeedsMembers { client } => provide_members(core, client),
        GroupEvent::Connection { client, state } => connection(core, client, state),
        GroupEvent::Join { client, state } => join_state(core, client, state),
        GroupEvent::Devices { client, devices } => remote_devices(core, client, devices),
        GroupEvent::Peek { client, peek } => {
            let thread = with_client(core, client, |a| a.thread.clone());
            if let Some(thread) = thread {
                peek_changed(core, client, &thread, &peek);
            }
        }
        GroupEvent::PeekResult { request_id, result } => {
            if let Some(tx) = core.calls.group.peeks.borrow_mut().remove(&request_id) {
                let _ = tx.send(result);
            }
        }
        GroupEvent::Ended { client, reason } => ended(core, client, reason),
        GroupEvent::Ring { group, ring_id, sender, update } => ring(core, group, ring_id, sender, update),
        GroupEvent::Levels { client, own, levels } => audio_levels(core, client, own, levels),
    }
}

fn engine_of(core: &Core) -> Option<Rc<dyn Engine>> {
    core.calls.engine.borrow().clone()
}

/// An opaque call message to one account (media keys of a group call), or to our own other devices (answers to a
/// ring, which end the ring there).
fn send_message(core: &Rc<Core>, recipient: Uuid, message: Vec<u8>, urgent: bool) {
    if offline(core, || format!("message {recipient} urgent={urgent}")) {
        return;
    }
    let core = core.clone();
    tokio::task::spawn_local(async move {
        let cm = super::signaling::opaque_to_proto(message, urgent);
        let ts = now_ms() as u64;
        let own = core.db.borrow().self_aci() == recipient.to_string();
        let result = if own {
            match core.net() {
                Ok(mut net) => match net.send_to_own_devices(cm, ts).await {
                    Err(e) if crate::send::no_messages_to_send(&e) => Ok(()),
                    other => other,
                },
                Err(e) => Err(e),
            }
        } else {
            crate::send::send_to_contact(&core, ServiceId::Aci(Aci::from(recipient)), cm, ts).await
        };
        if let Err(e) = result {
            warn!(own, error = %e, "group call message not sent");
        }
    });
}

/// An opaque call message to the group (a ring), or to some of its members.
fn send_to_group(core: &Rc<Core>, group: Vec<u8>, message: Vec<u8>, urgent: bool, recipients: Vec<Uuid>) {
    if offline(core, || format!("to group {} urgent={urgent} recipients={}", hex::encode(&group), recipients.len())) {
        return;
    }
    let core = core.clone();
    tokio::task::spawn_local(async move {
        let thread = format!("g:{}", hex::encode(&group));
        let cm = super::signaling::opaque_to_proto(message, urgent);
        let ts = now_ms() as u64;
        let result = async {
            if recipients.is_empty() {
                let mk = master_key(&core, &thread)?;
                core.net()?.send_to_group(&mk, ContentBody::CallMessage(cm), ts).await
            } else {
                for r in recipients {
                    crate::send::send_to_contact(&core, ServiceId::Aci(Aci::from(r)), cm.clone(), ts).await?;
                }
                Ok(())
            }
        }
        .await;
        match result {
            Ok(()) => debug!(thread = %thread, urgent, "group call message sent to the group"),
            Err(e) => warn!(thread = %thread, error = %e, "group call message to the group not sent"),
        }
    });
}

/// An HTTP request of the engine to the SFU, through the service's HTTP stack.
fn http(core: &Rc<Core>, request_id: u32, request: HttpRequest) {
    let core = core.clone();
    tokio::task::spawn_local(async move {
        let result = if offline(&core, || format!("http {} {}", request.method, request.url)) {
            Err(anyhow!("offline"))
        } else {
            match core.net() {
                Ok(net) => net.sfu_request(request.method, &request.url, &request.headers, request.body).await,
                Err(e) => Err(e),
            }
        };
        let answer = match result {
            Ok((status, body)) => {
                debug!(request_id, status, "SFU answered");
                Some((status, body))
            }
            Err(e) => {
                warn!(request_id, error = %e, "SFU request failed");
                None
            }
        };
        if let Some(e) = engine_of(&core) {
            if let Err(err) = e.http_response(request_id, answer) {
                debug!(request_id, error = %err, "SFU answer not taken");
            }
        }
    });
}

/// RingRTC needs the membership proof (group call token) of the call's group.
fn provide_proof(core: &Rc<Core>, client: u32) {
    let Some(thread) = with_client(core, client, |a| a.thread.clone()) else { return };
    let core = core.clone();
    tokio::task::spawn_local(async move {
        match (token(&core, &thread).await, engine_of(&core)) {
            (Ok(token), Some(e)) => {
                if let Err(err) = e.group_set_proof(client, token) {
                    debug!(client, error = %err, "membership proof not taken");
                }
            }
            (Err(err), _) => warn!(client, error = %err, "no membership proof for the group call"),
            _ => {}
        }
    });
}

fn provide_members(core: &Rc<Core>, client: u32) {
    let Some(thread) = with_client(core, client, |a| a.thread.clone()) else { return };
    let result = master_key(core, &thread).and_then(|mk| members(core, &thread, &mk));
    match (result, engine_of(core)) {
        (Ok(list), Some(e)) => {
            if let Err(err) = e.group_set_members(client, list) {
                debug!(client, error = %err, "members not taken");
            }
        }
        (Err(err), _) => warn!(client, error = %err, "no member list for the group call"),
        _ => {}
    }
}

/// The state shown for the call from connection and join state; while leaving the last one.
fn shown_state(a: &Active) -> &'static str {
    if a.leaving {
        return a.state;
    }
    match (a.connection, a.joined) {
        (Connection::Reconnecting, _) => "reconnecting",
        (Connection::Connected, true) => "connected",
        _ => "connecting",
    }
}

fn connection(core: &Rc<Core>, client: u32, state: Connection) {
    let changed = with_client(core, client, |a| {
        a.connection = state;
        let before = a.state;
        a.state = shown_state(a);
        before != a.state
    });
    debug!(client, state = ?state, "group call connection");
    if changed == Some(true) {
        emit(core);
    }
}

fn join_state(core: &Rc<Core>, client: u32, state: Join) {
    debug!(client, state = ?state, "group call join state");
    let changed = with_client(core, client, |a| {
        match state {
            Join::Joined(demux_id) => {
                a.joined = true;
                a.local_demux_id = demux_id;
                if a.connected_at == 0 {
                    a.connected_at = now_ms();
                }
            }
            Join::Pending(demux_id) => a.local_demux_id = demux_id,
            Join::NotJoined | Join::Joining => a.joined = false,
        }
        a.state = shown_state(a);
        !a.leaving
    });
    if changed == Some(true) {
        if matches!(state, Join::Joined(_)) {
            info!(client, "joined the group call");
            joined_and_known(core);
        }
        emit(core);
    }
}

/// Once the call is joined and its era known: the history learns it (Desktop
/// `updateCallHistoryForGroupCallOnLocalChanged`) and the group that we joined (`GroupCallUpdate`).
fn joined_and_known(core: &Rc<Core>) {
    let todo = with_active(core, |a| {
        if !a.joined || a.call_id == 0 {
            return None;
        }
        let creator = a.creator.clone()?;
        let era = a.sent_update.is_none().then(|| a.era.clone()).flatten();
        if era.is_some() {
            a.sent_update = era.clone();
        }
        Some((a.history(), creator, a.incoming, era, a.thread.clone()))
    })
    .flatten();
    let Some((call, creator, incoming, era, thread)) = todo else { return };
    let me = core.db.borrow().self_aci().to_owned();
    // A call we started is an outgoing ring (Desktop), one that rang here accepted, else joined.
    let event = if creator == me && !incoming { HistoryEvent::Ringing } else { HistoryEvent::Accepted };
    history::group_event(core, &call, event, None);
    if let Some(era) = era {
        send_update(core, &thread, &era);
    }
}

/// Tells the group that we joined or left the call of era `era` (`GroupCallUpdate`, as Desktop and Android).
fn send_update(core: &Rc<Core>, thread: &str, era: &str) {
    if offline(core, || format!("update {thread} {era}")) {
        return;
    }
    let (core, thread, era) = (core.clone(), thread.to_owned(), era.to_owned());
    tokio::task::spawn_local(async move {
        let ts = crate::send::own_timestamp(&core) as u64;
        let result = async {
            let mut dm = crate::send::data_message_base(&core, &thread, ts)?;
            dm.group_call_update = Some(data_message::GroupCallUpdate { era_id: Some(era.clone()) });
            let mk = master_key(&core, &thread)?;
            core.net()?.send_to_group(&mk, ContentBody::DataMessage(dm), ts).await
        }
        .await;
        match result {
            Ok(()) => debug!(thread = %thread, "group call update sent"),
            Err(e) => warn!(thread = %thread, error = %e, "group call update not sent"),
        }
    });
}

fn peek_changed(core: &Rc<Core>, client: u32, thread: &str, peek: &Peek) {
    let new_id = with_client(core, client, |a| {
        let count = peek.devices.len() + peek.pending;
        a.count = count;
        a.full = peek.max_devices.is_some_and(|m| count >= m as usize);
        if let Some(c) = peek.creator {
            a.creator = Some(c.to_string());
        }
        let id = peek.era.as_deref().map(call_id_from_era);
        let changed = id.is_some_and(|id| id != a.call_id);
        if let Some(id) = id {
            a.call_id = id;
            a.era = peek.era.clone();
        }
        changed
    });
    if new_id.is_none() {
        return;
    }
    let joined = with_client(core, client, |a| a.joined).unwrap_or(false);
    take_peek(core, thread, peek, joined);
    joined_and_known(core);
    debug!(client, devices = peek.devices.len(), "group call peek changed");
    emit(core);
}

/// The other devices in the call: participants, and video sizes until the interface asks itself.
fn remote_devices(core: &Rc<Core>, client: u32, devices: Vec<RemoteDevice>) {
    let request = with_client(core, client, |a| {
        let old = std::mem::take(&mut a.participants);
        a.participants = devices
            .iter()
            .map(|d| {
                let before = old.iter().find(|p| p.demux_id == d.demux_id);
                Participant {
                    demux_id: d.demux_id,
                    aci: d.aci.map(|u| u.to_string()).unwrap_or_default(),
                    // Unknown until the first heartbeat: microphone on, camera off.
                    audio: d.audio_muted != Some(true),
                    video: d.video_muted == Some(false),
                    presenting: d.presenting == Some(true),
                    speaker_at: d.speaker_ms as i64,
                    added_at: d.added_ms as i64,
                    speaking_until: before.map_or(0, |p| p.speaking_until),
                }
            })
            .collect();
        a.participants.sort_by_key(|p| (p.added_at, p.demux_id));
        (!a.explicit_video).then(|| {
            let (w, h) = if a.participants.len() > 4 { DEFAULT_VIDEO_MANY } else { DEFAULT_VIDEO };
            a.participants.iter().map(|p| VideoRequest { demux_id: p.demux_id, width: w, height: h }).collect::<Vec<_>>()
        })
    });
    let Some(request) = request else { return };
    if let (Some(requests), Some(e)) = (request, engine_of(core)) {
        let height = requests.first().map_or(0, |r| r.height);
        if let Err(err) = e.group_request_video(client, requests, height) {
            debug!(client, error = %err, "video sizes not asked");
        }
    }
    emit(core);
}

fn audio_levels(core: &Rc<Core>, client: u32, own: u16, levels: Vec<(u32, u16)>) {
    let now = now_ms();
    let changed = with_client(core, client, |a| {
        let before: Vec<bool> =
            std::iter::once(a.speaking_until > now).chain(a.participants.iter().map(|p| p.speaking_until > now)).collect();
        if own >= SPEAKING_LEVEL && a.mic {
            a.speaking_until = now + SPEAKING_HOLD_MS;
        }
        for (demux_id, level) in &levels {
            if *level >= SPEAKING_LEVEL {
                if let Some(p) = a.participants.iter_mut().find(|p| p.demux_id == *demux_id) {
                    p.speaking_until = now + SPEAKING_HOLD_MS;
                }
            }
        }
        let after: Vec<bool> =
            std::iter::once(a.speaking_until > now).chain(a.participants.iter().map(|p| p.speaking_until > now)).collect();
        before != after
    });
    if changed == Some(true) {
        emit(core);
    }
}

/// `call_state.reason` of a group call that ended.
fn reason_of(reason: GroupEnd) -> &'static str {
    match reason {
        GroupEnd::Left => "hangup_local",
        GroupEnd::Full => "full",
        GroupEnd::Removed | GroupEnd::Denied => "removed",
        GroupEnd::Busy => "busy",
        GroupEnd::ServerEnded | GroupEnd::ConnectionFailed | GroupEnd::JoinFailed | GroupEnd::Other => "failed",
    }
}

fn ended(core: &Rc<Core>, client: u32, reason: GroupEnd) {
    if with_client(core, client, |_| ()).is_none() {
        debug!(client, "a group call client that is not active ended");
        if let Some(e) = engine_of(core) {
            let _ = e.group_delete(client);
        }
        return;
    }
    let Some(a) = finish(core, reason_of(reason)) else { return };
    info!(call_id = a.call_id, client, reason = a.reason, "group call ended");
    if let Some(e) = engine_of(core) {
        if let Err(err) = e.group_delete(client) {
            debug!(client, error = %err, "group call client not deleted");
        }
    }
    if a.joined || a.connected_at > 0 {
        let duration = (a.connected_at > 0).then(|| now_ms() - a.connected_at);
        history::group_event(core, &a.history(), HistoryEvent::Hangup, duration);
    }
    if let Some(era) = &a.sent_update {
        send_update(core, &a.thread, era);
    }
    // Whether the others are still in the call.
    peek_later(core, &a.thread);
}

/// Whether a ring (or its end) counts here (Desktop `#handleGroupCallRingUpdate`): not in blocked groups, groups
/// we left or are only invited to, not when the ringer is no member (any more), and in a group where only admins
/// may send only from an admin. `ringer` is None for the answer of another device of ours.
fn ring_allowed(core: &Core, thread: &str, ringer: Option<&str>) -> std::result::Result<(), &'static str> {
    if usable(core, thread).is_err() {
        return Err("not a usable group");
    }
    let Some(ringer) = ringer else { return Ok(()) };
    let db = core.db.borrow();
    if db.group_member(thread, ringer).unwrap_or(None) == Some(false) {
        return Err("the ringer is no member");
    }
    if db.group_admins_only(thread, ringer).unwrap_or_default() == (true, false) {
        return Err("the ringer is no admin of a group where only admins may send");
    }
    Ok(())
}

/// Rings that ended (here, on another device of ours, by the ringer): ring id -> when (ms). Kept in the database,
/// as Desktop does: the end of a ring may arrive before the ring, also across a restart.
fn ended_rings(core: &Core) -> HashMap<i64, i64> {
    let now = now_ms();
    let stored = core.db.borrow().kv_get(ENDED_RINGS).ok().flatten();
    let mut rings: HashMap<i64, i64> = stored.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    rings.retain(|_, t| now - *t < ENDED_RING_MS);
    rings
}

fn remember_ended_ring(core: &Core, ring_id: i64) {
    let mut rings = ended_rings(core);
    rings.insert(ring_id, now_ms());
    let stored = serde_json::to_string(&rings).unwrap_or_default();
    if let Err(e) = core.db.borrow().kv_set(ENDED_RINGS, &stored) {
        warn!(error = %e, "cannot remember the end of a ring");
    }
}

fn ring(core: &Rc<Core>, group: Vec<u8>, ring_id: i64, sender: Uuid, update: RingUpdate) {
    let group_hex = hex::encode(&group);
    let thread = format!("g:{group_hex}");
    let ringer = sender.to_string();
    let call_id = ring_id as u64;
    let now = now_ms();
    info!(call_id, update = ?update, thread = %thread, "group ring");
    // The answer of another device of ours comes from our own account, everything else from the ringer.
    let from_ringer = ringer != core.db.borrow().self_aci();
    let ringer_known = from_ringer.then(|| ringer.clone());
    let call = GroupCall { call_id, group: group_hex.clone(), creator: ringer_known.clone(), reporter: ringer_known.clone(), ts: now };
    if update == RingUpdate::Requested && !from_ringer {
        // Our other devices answer rings, they do not ring here.
        info!(call_id, "group ring of our own account ignored");
        return;
    }
    if update != RingUpdate::Requested {
        // The ring ended: on another device of ours, by the ringer, or it expired.
        let rung_by = core.calls.group.active.borrow().as_ref().and_then(|a| {
            a.ring.as_ref().filter(|r| r.0 == ring_id && a.state == "incoming").map(|r| r.1.clone())
        });
        // Only the ringer can call a ring off (any member of the group knows its id).
        if update == RingUpdate::CancelledByRinger && rung_by.as_ref().is_some_and(|r| *r != ringer) {
            info!(call_id, "group ring cancelled by someone else than the ringer ignored");
            return;
        }
        if rung_by.is_some() {
            let reason = match update {
                RingUpdate::AcceptedElsewhere => "accepted_elsewhere",
                RingUpdate::DeclinedElsewhere => "declined_elsewhere",
                RingUpdate::BusyElsewhere => "busy_elsewhere",
                RingUpdate::BusyLocally => "busy",
                RingUpdate::Expired | RingUpdate::CancelledByRinger | RingUpdate::Requested => "missed",
            };
            finish(core, reason);
        }
        if ring_allowed(core, &thread, ringer_known.as_deref()).is_ok() {
            remember_ended_ring(core, ring_id);
            match update {
                RingUpdate::AcceptedElsewhere => history::group_event_elsewhere(core, &call, HistoryEvent::Accepted),
                RingUpdate::DeclinedElsewhere => history::group_event_elsewhere(core, &call, HistoryEvent::Declined),
                _ => history::group_event(core, &call, HistoryEvent::Missed, None),
            }
        }
        return;
    }
    peek_later(core, &thread);
    if let Err(why) = ring_allowed(core, &thread, ringer_known.as_deref()) {
        info!(call_id, why, "group ring ignored");
        return;
    }
    let cancel = |reason: Option<RingCancel>| {
        if let Some(e) = engine_of(core) {
            if let Err(err) = e.cancel_group_ring(&group, ring_id, reason) {
                debug!(call_id, error = %err, "ring not cancelled");
            }
        }
    };
    let ring_here = if ended_rings(core).contains_key(&ring_id) {
        info!(call_id, "group ring was answered before it arrived");
        cancel(None);
        false
    } else if core.calls.busy() {
        info!(call_id, "group ring during another call");
        cancel(Some(RingCancel::Busy));
        false
    } else if {
        let db = core.db.borrow();
        db.thread_muted(&thread, now).unwrap_or(false) && !crate::storage::calls_ring_when_muted(&db, &thread)
    } {
        info!(call_id, "group ring in a muted chat does not ring");
        false
    } else {
        true
    };
    if ring_here {
        let mut a = new_active(&thread, &group_hex, call_id, Some(ringer.clone()), Some((ring_id, ringer.clone())), false);
        a.state = "incoming";
        *core.calls.group.active.borrow_mut() = Some(a);
        info!(call_id, "group call rings");
        emit(core);
    }
    let event = if ring_here { HistoryEvent::Ringing } else { HistoryEvent::Started };
    history::group_event(core, &call, event, None);
}

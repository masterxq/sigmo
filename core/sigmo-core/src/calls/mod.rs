// SPDX-License-Identifier: AGPL-3.0-or-later
//! 1:1 voice and video calls (docs/schnittstelle.md "Anrufe") and group calls (`group`, "Gruppenanrufe").
//! RingRTC does the call itself (`engine`); the core carries its signaling over the normal sending and receiving
//! paths (`signaling`), fetches TURN servers, applies the rules before anything rings, keeps the call history
//! (`history`) and reports the active call (event `call_state`, query `call_active`). There is at most one call
//! at a time.

pub mod engine;
pub mod group;
pub mod history;
pub mod signaling;
#[cfg(feature = "calls")]
pub(crate) mod sys;
#[cfg(test)]
mod group_tests;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use presage::libsignal_service::content::Content;
use presage::libsignal_service::proto::CallMessage;
use presage::libsignal_service::protocol::{Aci, DeviceId, IdentityKeyStore, ProtocolAddress, ServiceId};
use presage::store::Store;
use serde_json::{json, Value};
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::core::Core;
use crate::ids::{self, ThreadRef};
use crate::timeline::now_ms;
use engine::{EndReason, Engine, Event, State};
use history::{Detail, Event as HistoryEvent};
use signaling::{HangupKind, Signal};

/// The active call as the query `call_active` answers it (a `call_state` object or null). Shared with the query
/// path, which runs on the caller's thread.
#[derive(Clone, Default)]
pub struct Shared(Arc<Mutex<Option<Value>>>);

impl Shared {
    pub fn get(&self) -> Value {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).clone().unwrap_or(Value::Null)
    }

    fn set(&self, v: Option<Value>) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = v;
    }
}

/// Calls of the core thread.
#[derive(Default)]
pub struct Calls {
    pub shared: Shared,
    /// Created at the first call (incoming or outgoing) and kept for the life of the core.
    engine: RefCell<Option<Rc<dyn Engine>>>,
    active: RefCell<Option<Active>>,
    /// Offers handed to the engine that did not start a call yet: what the history needs if the engine rejects
    /// them (busy, too old), and the caller's device.
    offers: RefCell<HashMap<u64, (history::Call, u32)>>,
    /// Signaling messages go out one after another, in the order RingRTC made them.
    send_lock: tokio::sync::Mutex<()>,
    pub(crate) group: group::State,
    /// Signaling messages of unit tests without the demo service, which never reach the network.
    #[cfg(test)]
    pub(crate) sent: RefCell<Vec<SentSignal>>,
}

impl Calls {
    /// Whether a call is active (1:1 or group, also while it rings here).
    pub fn busy(&self) -> bool {
        self.active.borrow().is_some() || self.group.busy()
    }
}

/// A signaling message as unit tests see it: peer, call id, device, signal.
#[cfg(test)]
pub(crate) type SentSignal = (String, u64, Option<u32>, Signal);

/// The call in progress.
#[derive(Debug, Clone)]
struct Active {
    call: history::Call,
    state: &'static str,
    reason: &'static str,
    mic: bool,
    local_video: bool,
    remote_video: bool,
    remote_audio: bool,
    connected_at: i64,
    relayed: bool,
    /// The interface knows the call (an incoming call only once it rings).
    announced: bool,
    /// Accepted here or by the callee: the history records it as accepted.
    accepted: bool,
    /// The user declined it here (an incoming call ended by our hangup before accepting).
    declined: bool,
    /// The caller's device of an incoming call (0: unknown, or an outgoing call).
    caller_device: u32,
}

impl Active {
    fn json(&self) -> Value {
        json!({
            "call_id": self.call.call_id.to_string(),
            "thread": self.call.thread(),
            "direction": if self.call.incoming { "incoming" } else { "outgoing" },
            "video": self.call.video,
            "state": self.state,
            "reason": self.reason,
            "mic": self.mic,
            "local_video": self.local_video,
            "remote_video": self.remote_video,
            "remote_audio": self.remote_audio,
            "connected_at": self.connected_at,
            "relayed": self.relayed,
        })
    }
}

/// Whether calls can be made: the query `calls_available` (this build has calls and the library loads), or an
/// engine is there already.
fn available(core: &Core) -> bool {
    core.calls.engine.borrow().is_some() || engine::library_available()
}

fn require_available(core: &Core) -> Result<()> {
    if !available(core) {
        bail!("calls_unavailable");
    }
    Ok(())
}

/// The engine, created at first use; its events are handled on the core thread.
fn engine(core: &Rc<Core>) -> Result<Rc<dyn Engine>> {
    if let Some(e) = core.calls.engine.borrow().clone() {
        return Ok(e);
    }
    let me = Uuid::parse_str(core.db.borrow().self_aci()).map_err(|_| anyhow!("not_registered"))?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut e = engine::create(tx.clone(), me, core.demo.is_some())?;
    if let Some(server) = &core.demo {
        // The demo has no SFU: its group calls are played there.
        e = crate::demo::group_calls::wrap(server, e, tx);
    }
    let e: Rc<dyn Engine> = e.into();
    info!("call engine started");
    install(core, e.clone(), rx);
    Ok(e)
}

/// Uses `e` as the engine of this core, with its events from `rx`.
pub(crate) fn install(core: &Rc<Core>, e: Rc<dyn Engine>, mut rx: tokio::sync::mpsc::UnboundedReceiver<Event>) {
    *core.calls.engine.borrow_mut() = Some(e);
    let core = core.clone();
    tokio::task::spawn_local(async move {
        while let Some(ev) = rx.recv().await {
            on_event(&core, ev);
        }
    });
}

fn own_device(core: &Core) -> Result<u32> {
    Ok(core.net()?.account().device_id)
}

/// Announces the active call (`call_state`) and keeps it for `call_active`; an ended call is announced once and
/// then forgotten.
fn emit(core: &Core) {
    let v = {
        let active = core.calls.active.borrow();
        match active.as_ref() {
            Some(a) if a.announced => a.json(),
            _ => return,
        }
    };
    let ended = v["state"] == "ended";
    core.calls.shared.set((!ended).then(|| v.clone()));
    core.emit.emit("call_state", v);
}

fn with_active<R>(core: &Core, call_id: u64, f: impl FnOnce(&mut Active) -> R) -> Option<R> {
    let mut active = core.calls.active.borrow_mut();
    active.as_mut().filter(|a| a.call.call_id == call_id).map(f)
}

fn parse_call_id(cmd: &Value) -> Result<u64> {
    let v = &cmd["call_id"];
    v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_u64()).ok_or_else(|| anyhow!("not_found"))
}

// ------------------------------------------------------------------------------------------------- commands

/// `call_start {thread, video}`.
pub fn start(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    require_available(core)?;
    core.require_registered()?;
    let thread = cmd["thread"].as_str().unwrap_or_default();
    let peer = match ids::parse_thread(thread)? {
        ThreadRef::Contact(ServiceId::Aci(aci)) => Uuid::from(aci).to_string(),
        ThreadRef::Group(_) => return group::start(core, cmd, thread),
        _ => bail!("not_supported"),
    };
    if core.calls.busy() {
        bail!("busy");
    }
    if core.db.borrow().contact_blocked(&peer)? {
        bail!("blocked");
    }
    let video = cmd["video"].as_bool().unwrap_or(false);
    let e = engine(core)?;
    reset_media(&*e, video)?;
    let call_id = e.start(&peer, video, own_device(core)?)?;
    let call = history::Call { call_id, peer: peer.clone(), incoming: false, video, ts: now_ms() };
    info!(call_id, thread = %thread, video, "outgoing call");
    *core.calls.active.borrow_mut() = Some(Active {
        call: call.clone(),
        state: "outgoing",
        reason: "",
        mic: true,
        local_video: video,
        remote_video: false,
        remote_audio: true,
        connected_at: 0,
        relayed: false,
        announced: true,
        accepted: false,
        declined: false,
        caller_device: 0,
    });
    emit(core);
    history::local_event(core, &call, HistoryEvent::Started, Detail::None, None);
    Ok(json!({"call_id": call_id.to_string()}))
}

/// Each call begins with the microphone on and the camera as asked; the engine keeps both from the call before.
fn reset_media(e: &dyn Engine, video: bool) -> Result<()> {
    e.set_mic(true)?;
    e.set_video(video)
}

/// The active call `call_id` if it is incoming and still rings here.
fn ringing_here(core: &Core, call_id: u64) -> bool {
    core.calls
        .active
        .borrow()
        .as_ref()
        .is_some_and(|a| a.call.call_id == call_id && a.call.incoming && a.state == "incoming")
}

/// `call_accept {call_id, video}`.
pub fn accept(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    require_available(core)?;
    let call_id = parse_call_id(cmd)?;
    if core.calls.group.has(call_id) {
        return group::accept(core, call_id, cmd["video"].as_bool().unwrap_or(false));
    }
    if !ringing_here(core, call_id) {
        bail!("not_found");
    }
    let video = cmd["video"].as_bool().unwrap_or(false);
    let e = engine(core)?;
    info!(call_id, video, "accepting the call");
    e.accept(call_id)?;
    if video {
        e.set_video(true)?;
    }
    with_active(core, call_id, |a| {
        a.state = "connecting";
        a.local_video = video;
    });
    emit(core);
    Ok(json!({"call_id": call_id.to_string()}))
}

/// `call_decline {call_id}`.
pub fn decline(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    require_available(core)?;
    let call_id = parse_call_id(cmd)?;
    if core.calls.group.has(call_id) {
        return group::decline(core, call_id);
    }
    if !ringing_here(core, call_id) {
        bail!("not_found");
    }
    info!(call_id, "declining the call");
    with_active(core, call_id, |a| a.declined = true);
    engine(core)?.hangup()?;
    Ok(json!({}))
}

/// `call_hangup {call_id}`.
pub fn hangup(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    require_available(core)?;
    let call_id = parse_call_id(cmd)?;
    if core.calls.group.has(call_id) {
        return group::hangup(core, call_id);
    }
    if with_active(core, call_id, |a| {
        if a.call.incoming && a.state == "incoming" {
            a.declined = true;
        }
    })
    .is_none()
    {
        bail!("not_found");
    }
    info!(call_id, "hanging up");
    engine(core)?.hangup()?;
    Ok(json!({}))
}

/// `call_set {call_id, mic?, video?}`.
pub fn set(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    require_available(core)?;
    let call_id = parse_call_id(cmd)?;
    let (mic, video) = (cmd["mic"].as_bool(), cmd["video"].as_bool());
    if core.calls.group.has(call_id) {
        return group::set(core, call_id, mic, video);
    }
    if with_active(core, call_id, |a| {
        if let Some(m) = mic {
            a.mic = m;
        }
        if let Some(v) = video {
            a.local_video = v;
        }
    })
    .is_none()
    {
        bail!("not_found");
    }
    let e = engine(core)?;
    if let Some(m) = mic {
        e.set_mic(m)?;
    }
    if let Some(v) = video {
        e.set_video(v)?;
    }
    emit(core);
    Ok(json!({}))
}

/// The account goes away (logout): the active call ends here and the engine, which belongs to the account, is
/// dropped (no events come from it after that).
pub fn account_gone(core: &Core) {
    let e = core.calls.engine.borrow_mut().take();
    group::account_gone(core, e.as_ref());
    core.calls.offers.borrow_mut().clear();
    let Some(mut a) = core.calls.active.borrow_mut().take() else { return };
    if let Some(e) = e {
        let _ = e.hangup();
    }
    a.state = "ended";
    a.reason = "hangup_local";
    *core.calls.active.borrow_mut() = Some(a);
    emit(core);
    core.calls.active.borrow_mut().take();
}

/// The core stops: a call in progress is hung up and its hangup sent (about a second at most). A call that rings
/// here is left alone: it goes on ringing on our other devices.
pub async fn shutdown(core: &Rc<Core>) {
    let Some(e) = core.calls.engine.borrow().clone() else { return };
    let direct = core.calls.active.borrow().as_ref().is_some_and(|a| a.state != "incoming");
    let group_client = core.calls.group.client_in_call();
    if !direct && group_client.is_none() {
        return;
    }
    info!("hanging up, the core stops");
    let result = match group_client {
        Some(client) => e.group_disconnect(client),
        None => e.hangup(),
    };
    if let Err(err) = result {
        debug!(error = %err, "no hangup");
        return;
    }
    // The engine ends the call and hands over its hangup; signaling goes out in order (`send_lock`).
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    while core.calls.busy() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::task::yield_now().await;
    let _ = tokio::time::timeout(Duration::from_millis(700), core.calls.send_lock.lock()).await;
}

/// The network became metered or no longer is (command `network`): the active call adapts its bit rate.
pub fn network_changed(core: &Core) {
    if !core.calls.busy() {
        return;
    }
    let e = core.calls.engine.borrow().clone();
    if let Some(e) = e {
        if let Err(err) = e.set_low_data(core.metered.get()) {
            debug!(error = %err, "data mode not changed");
        }
    }
}

// ----------------------------------------------------------------------------------------------- receiving

/// Identity keys for RingRTC (32 bytes, without the key type): the peer's and ours.
async fn identity_keys(core: &Core, peer: &str) -> Result<(Vec<u8>, Vec<u8>)> {
    let store = core.store.aci_protocol_store();
    let address = ProtocolAddress::new(peer.to_owned(), DeviceId::try_from(1u32).map_err(|e| anyhow!("{e}"))?);
    let theirs = store
        .get_identity(&address)
        .await
        .map_err(|e| anyhow!("identity store: {e}"))?
        .ok_or_else(|| anyhow!("no identity key of the caller"))?;
    let ours = store.get_identity_key_pair().await.map_err(|e| anyhow!("identity store: {e}"))?;
    Ok((theirs.public_key().public_key_bytes().to_vec(), ours.public_key().public_key_bytes().to_vec()))
}

/// A `CallMessage` from `content`'s sender. Runs in the order messages arrive (an offer before its ICE
/// candidates).
pub async fn on_message(core: &Rc<Core>, content: &Content, cm: &CallMessage) {
    let meta = &content.metadata;
    let ServiceId::Aci(aci) = meta.sender else { return };
    let peer = Uuid::from(aci).to_string();
    // Like Signal: call messages of a blocked contact are dropped (calls, group rings); they learn nothing.
    if core.db.borrow().contact_blocked(&peer).unwrap_or(false) {
        debug!("call message of a blocked contact dropped");
        return;
    }
    let received = signaling::from_proto(cm);
    let dropped = signaling::dropped_parts(cm, &received);
    if dropped > 0 {
        debug!(dropped, "incomplete parts of a call message dropped");
    }
    let device = core.net().map(|n| n.account().device_id).unwrap_or(1);
    if !received.for_device(device) {
        debug!("call message for another device of ours");
        return;
    }
    let sender_device = u32::from(meta.sender_device);
    let sent = meta.client_timestamp.timestamp_millis();
    if let Some((data, _)) = received.opaque {
        // Group calls and rings, also from our own devices (ring answered there).
        opaque(core, Uuid::from(aci), sender_device, device, data, sent);
    }
    if peer == core.db.borrow().self_aci() {
        return;
    }
    for (call_id, signal) in received.signals {
        debug!(call_id, kind = signal.name(), sender_device, "call signaling received");
        match signal {
            Signal::Offer { video, opaque } => {
                // An offer to our phone number identity comes from someone who does not know our account.
                if matches!(meta.destination, ServiceId::Pni(_)) {
                    info!(call_id, "call to our phone number identity ignored");
                    continue;
                }
                let call = history::Call { call_id, peer: peer.clone(), incoming: true, video, ts: sent };
                offer(core, call, opaque, sender_device, device, sent).await;
            }
            other => {
                let e = core.calls.engine.borrow().clone();
                match e {
                    Some(e) => {
                        let result = match other {
                            Signal::Answer { opaque } => match identity_keys(core, &peer).await {
                                Ok((theirs, ours)) => e.received_answer(&peer, call_id, sender_device, opaque, theirs, ours),
                                Err(err) => Err(err),
                            },
                            Signal::Ice { candidates } => e.received_ice(&peer, call_id, sender_device, candidates),
                            Signal::Hangup(h) => e.received_hangup(&peer, call_id, sender_device, h),
                            Signal::Busy => e.received_busy(&peer, call_id, sender_device),
                            Signal::Offer { .. } => unreachable!("handled above"),
                        };
                        if let Err(err) = result {
                            debug!(call_id, error = %err, "call signaling not taken");
                        }
                    }
                    // Without a running engine nothing rings here; the history still learns how the call ended.
                    None => {
                        if let Signal::Hangup(h) = other {
                            hangup_without_engine(core, &peer, call_id, h);
                        }
                    }
                }
            }
        }
    }
}

/// An opaque call message (group calls, rings) for the engine, which is started for it if needed.
fn opaque(core: &Rc<Core>, sender: Uuid, sender_device: u32, device: u32, data: Vec<u8>, sent: i64) {
    let e = match engine(core) {
        Ok(e) => e,
        Err(err) => {
            debug!(error = %err, "opaque call message, but no call engine");
            return;
        }
    };
    let age = Duration::from_millis(u64::try_from(now_ms() - sent).unwrap_or(0));
    if let Err(err) = e.received_call_message(sender, sender_device, device, data, age) {
        debug!(error = %err, "opaque call message not taken");
    }
}

/// How long an offer is remembered for the history while RingRTC decides about it (it drops offers older than a
/// minute itself).
const OFFER_KEPT_MS: i64 = 5 * 60 * 1000;

/// An incoming offer: the rules decide whether it may ring, then RingRTC checks it.
async fn offer(core: &Rc<Core>, call: history::Call, opaque: Vec<u8>, sender_device: u32, device: u32, sent: i64) {
    let call_id = call.call_id;
    if !core.db.borrow().contact_accepted(&call.peer).unwrap_or(false) {
        // A message request: like Android, the caller learns that we have to accept them first; here it is a
        // missed call.
        info!(call_id, "incoming call of a message request does not ring");
        send_signal(core, call.peer.clone(), call_id, None, Signal::Hangup(HangupKind::NeedPermission(Some(device))), false);
        history::local_event(core, &call, HistoryEvent::Missed, Detail::None, None);
        return;
    }
    if core.calls.group.busy() {
        // RingRTC answers busy itself during a group call it runs, not while a group call rings here.
        info!(call_id, "incoming call during a group call");
        send_signal(core, call.peer.clone(), call_id, Some(sender_device), Signal::Busy, false);
        history::local_event(core, &call, HistoryEvent::Missed, Detail::None, None);
        return;
    }
    // Like Signal: a muted chat rings only where its setting (or the account's) lets calls through; the caller is
    // not told, another device of ours may still take it.
    let thread = call.thread();
    let silenced = {
        let db = core.db.borrow();
        db.thread_muted(&thread, now_ms()).unwrap_or(false) && !crate::storage::calls_ring_when_muted(&db, &thread)
    };
    if silenced {
        info!(call_id, "incoming call in a muted chat does not ring");
        history::local_event(core, &call, HistoryEvent::Missed, Detail::None, None);
        return;
    }
    let e = match engine(core) {
        Ok(e) => e,
        Err(err) => {
            info!(call_id, error = %err, "incoming call, but no call engine");
            history::local_event(core, &call, HistoryEvent::Ringing, Detail::None, None);
            return;
        }
    };
    let (theirs, ours) = match identity_keys(core, &call.peer).await {
        Ok(k) => k,
        Err(err) => {
            warn!(call_id, error = %err, "incoming call without identity keys");
            history::local_event(core, &call, HistoryEvent::Missed, Detail::None, None);
            return;
        }
    };
    let age = Duration::from_millis(u64::try_from(now_ms() - sent).unwrap_or(0));
    info!(call_id, age_s = age.as_secs(), video = call.video, "incoming call");
    let peer = call.peer.clone();
    let video = call.video;
    {
        // Offers RingRTC neither started nor rejected are not kept forever.
        let mut offers = core.calls.offers.borrow_mut();
        offers.retain(|_, (o, _)| now_ms() - o.ts < OFFER_KEPT_MS);
        offers.insert(call_id, (call.clone(), sender_device));
    }
    let offer = engine::Offer { video, opaque, age, sender_device, receiver_device: device, sender_identity: theirs, receiver_identity: ours };
    if let Err(err) = e.received_offer(&peer, call_id, offer) {
        warn!(call_id, error = %err, "offer not taken");
        core.calls.offers.borrow_mut().remove(&call_id);
        history::local_event(core, &call, HistoryEvent::Missed, Detail::None, None);
    }
}

/// A hangup for a call that this build cannot ring: the history follows it (accepted or declined elsewhere,
/// cancelled by the caller).
fn hangup_without_engine(core: &Rc<Core>, peer: &str, call_id: u64, h: HangupKind) {
    let Ok(Some(row)) = core.db.borrow().call_message(&call_id.to_string()) else { return };
    if row.thread != ids::contact_thread(peer) || row.call["direction"] != "incoming" {
        return;
    }
    let call = history::Call {
        call_id,
        peer: peer.to_owned(),
        incoming: true,
        video: row.call["video"].as_bool().unwrap_or(false),
        ts: row.ts,
    };
    let event = match h {
        HangupKind::AcceptedOnAnotherDevice(_) => HistoryEvent::Accepted,
        HangupKind::Normal => HistoryEvent::RemoteHangup,
        _ => HistoryEvent::Missed,
    };
    history::local_event(core, &call, event, Detail::None, None);
}

/// Another device of ours reports (`CallEvent` sync) that it accepted or declined the incoming call that rings here
/// (`device`: that device). The caller tells all our devices the same with a hangup, but only once its connection
/// to the answering device stands, and only if its message gets through; this word comes from our own device. The
/// engine ends the call as on that hangup, without sending anything; the hangup arriving later finds no call.
pub(crate) fn answered_elsewhere(core: &Rc<Core>, peer: &str, call_id: u64, accepted: bool, device: u32) {
    let caller_device = match core.calls.active.borrow().as_ref() {
        Some(a) if a.call.call_id == call_id && a.call.peer == peer && a.call.incoming && a.state == "incoming" => a.caller_device,
        _ => return,
    };
    let e = core.calls.engine.borrow().clone();
    let Some(e) = e.filter(|_| caller_device != 0) else { return };
    info!(call_id, accepted, device, "the call that rings here was answered on another device of ours");
    let hangup = if accepted { HangupKind::AcceptedOnAnotherDevice(device) } else { HangupKind::DeclinedOnAnotherDevice(device) };
    if let Err(err) = e.received_hangup(peer, call_id, caller_device, hangup) {
        debug!(call_id, error = %err, "hangup not taken");
    }
}

// ------------------------------------------------------------------------------------------------- sending

/// How long a signaling message that failed for a connection error waits before its second try.
const SEND_RETRY_DELAY: Duration = Duration::from_millis(500);

/// Sends a signaling message to the peer (to one device or all). `report`: tell the engine how it went.
fn send_signal(core: &Rc<Core>, peer: String, call_id: u64, device: Option<u32>, signal: Signal, report: bool) {
    // Unit tests run on an account without network; the demo service answers like the real one.
    #[cfg(test)]
    if core.demo.is_none() {
        return core.calls.sent.borrow_mut().push((peer, call_id, device, signal));
    }
    let core = core.clone();
    tokio::task::spawn_local(async move {
        let _order = core.calls.send_lock.lock().await;
        let kind = signal.name();
        let result = async {
            let to = ServiceId::Aci(Aci::from(Uuid::parse_str(&peer).map_err(|_| anyhow!("invalid peer"))?));
            let cm = signaling::to_proto(call_id, &signal, device);
            let ts = now_ms() as u64;
            let first = crate::send::send_to_contact(&core, to, cm.clone(), ts).await;
            // A failed message ends the call (RingRTC). Signal's clients send again over the REST API when the
            // websocket fails; here one more try a moment later, so that a closing websocket does not end it.
            match first {
                Err(e) if matches!(crate::send::classify(&e), crate::send::Failure::Network) => {
                    debug!(call_id, kind, error = %e, "call signaling not sent, trying again");
                    tokio::time::sleep(SEND_RETRY_DELAY).await;
                    crate::send::send_to_contact(&core, to, cm, ts).await
                }
                other => other,
            }
        }
        .await;
        match &result {
            Ok(()) => debug!(call_id, kind, urgent = signal.urgent(), "call signaling sent"),
            Err(e) => warn!(call_id, kind, error = %e, "call signaling not sent"),
        }
        if report {
            let e = core.calls.engine.borrow().clone();
            if let Some(e) = e {
                if let Err(err) = e.message_sent(call_id, result.is_ok()) {
                    debug!(call_id, error = %err, "signaling result not taken");
                }
            }
        }
    });
}

// -------------------------------------------------------------------------------------------- engine events

/// Handles an event of the engine on the core thread.
pub(crate) fn on_event(core: &Rc<Core>, ev: Event) {
    match ev {
        Event::Send { peer, call_id, device, signal } => send_signal(core, peer, call_id, device, signal, true),
        Event::Start { peer, call_id, outgoing, video } => started(core, peer, call_id, outgoing, video),
        Event::State { call_id, state } => state_changed(core, call_id, state),
        Event::Ended { call_id, reason } => ended(core, call_id, reason),
        Event::RemoteMedia { peer, video, enabled } => {
            let changed = core.calls.active.borrow_mut().as_mut().filter(|a| a.call.peer == peer).is_some_and(|a| {
                let field = if video { &mut a.remote_video } else { &mut a.remote_audio };
                let changed = *field != enabled;
                *field = enabled;
                changed
            });
            if changed {
                emit(core);
            }
        }
        Event::Group(ev) => group::on_event(core, ev),
        Event::Relayed { relayed } => {
            let changed = core.calls.active.borrow_mut().as_mut().is_some_and(|a| {
                let changed = a.relayed != relayed;
                a.relayed = relayed;
                changed
            });
            if changed {
                debug!(relayed, "media route changed");
                emit(core);
            }
        }
    }
}

/// RingRTC created a call: an incoming one becomes the active call (announced once it rings); both go on with
/// the TURN servers of the account.
fn started(core: &Rc<Core>, peer: String, call_id: u64, outgoing: bool, video: bool) {
    if !outgoing {
        let offered = core.calls.offers.borrow_mut().remove(&call_id);
        let (call, caller_device) =
            offered.unwrap_or((history::Call { call_id, peer, incoming: true, video, ts: now_ms() }, 0));
        let mut active = core.calls.active.borrow_mut();
        if active.is_some() {
            warn!(call_id, "a second call started while one is active");
            return;
        }
        *active = Some(Active {
            call,
            state: "incoming",
            reason: "",
            mic: true,
            local_video: false,
            remote_video: false,
            remote_audio: true,
            connected_at: 0,
            relayed: false,
            announced: false,
            accepted: false,
            declined: false,
            caller_device,
        });
        drop(active);
        if let Some(e) = core.calls.engine.borrow().clone() {
            if let Err(err) = reset_media(&*e, false) {
                debug!(call_id, error = %err, "microphone and camera not reset");
            }
        }
    } else if with_active(core, call_id, |_| ()).is_none() {
        warn!(call_id, "outgoing call started that the core does not know");
        return;
    }
    let core = core.clone();
    tokio::task::spawn_local(async move {
        let ice = ice_servers(&core, call_id).await;
        if with_active(&core, call_id, |_| ()).is_none() {
            debug!(call_id, "call ended while fetching TURN servers");
            return;
        }
        let e = core.calls.engine.borrow().clone();
        if let Some(e) = e {
            // Signal's "always relay calls"; the demo has no relays, both ends are in this process.
            let relay_only = crate::options::current(&core).calls_relay && core.demo.is_none();
            debug!(call_id, servers = ice.len(), relay_only, "call proceeds");
            if let Err(err) = e.proceed(call_id, ice, core.metered.get(), relay_only) {
                warn!(call_id, error = %err, "call cannot proceed");
            }
        }
    });
}

/// The account's TURN servers for a call (fetched for each call, they are short-lived). Without them the call
/// goes on without relay. Unit tests never reach the network.
async fn ice_servers(core: &Core, call_id: u64) -> Vec<engine::IceServer> {
    if cfg!(test) {
        return Vec::new();
    }
    let Ok(net) = core.net() else { return Vec::new() };
    match net.turn_servers().await {
        Ok(relays) => engine::ice_servers(&relays),
        Err(e) => {
            warn!(call_id, error = %e, "no TURN servers, the call goes on without relay");
            Vec::new()
        }
    }
}

fn state_changed(core: &Rc<Core>, call_id: u64, state: State) {
    let now = now_ms();
    let mut record = None;
    let known = with_active(core, call_id, |a| {
        match state {
            State::Ringing if a.call.incoming => {
                a.announced = true;
                a.state = "incoming";
                record = Some(HistoryEvent::Ringing);
            }
            State::Ringing => {
                a.state = "ringing";
                record = Some(HistoryEvent::Ringing);
            }
            State::Connected => {
                a.state = "connected";
                if !a.accepted {
                    a.accepted = true;
                    a.connected_at = now;
                    record = Some(HistoryEvent::Accepted);
                }
            }
            State::Reconnecting => a.state = "reconnecting",
        }
        a.call.clone()
    });
    let Some(call) = known else {
        debug!(call_id, state = ?state, "state of a call that is not active");
        return;
    };
    debug!(call_id, state = ?state, "call state");
    if state == State::Ringing && call.incoming {
        info!(call_id, "incoming call rings");
    }
    emit(core);
    if let Some(event) = record {
        history::local_event(core, &call, event, Detail::None, None);
    }
}

/// `call_state.reason` for a call that ended.
fn reason_of(reason: EndReason, incoming: bool, accepted: bool, declined: bool) -> &'static str {
    use EndReason as R;
    match reason {
        R::LocalHangup if declined => "declined_local",
        R::LocalHangup => "hangup_local",
        R::RemoteHangup if accepted => "hangup_remote",
        R::RemoteHangup if incoming => "missed",
        R::RemoteHangup => "declined_remote",
        R::RemoteNeedPermission => "need_permission",
        R::AcceptedElsewhere => "accepted_elsewhere",
        R::DeclinedElsewhere => "declined_elsewhere",
        R::BusyElsewhere => "busy_elsewhere",
        R::RemoteBusy | R::OfferWhileActive => "busy",
        R::Timeout => "missed",
        R::OfferExpired => "too_old",
        R::Glare
        | R::Recall
        | R::InternalFailure
        | R::SignalingFailure
        | R::ConnectionFailure
        | R::Dropped
        | R::Other
        | R::OfferGlare => "failed",
    }
}

/// The history event of an ended call (Desktop `endedReasonToEvent`) and what only this device knows.
fn history_of(reason: EndReason, accepted: bool) -> (HistoryEvent, Detail) {
    use EndReason as R;
    if accepted {
        return (HistoryEvent::Accepted, Detail::None);
    }
    match reason {
        R::AcceptedElsewhere => (HistoryEvent::Accepted, Detail::None),
        R::RemoteHangup => (HistoryEvent::RemoteHangup, Detail::None),
        R::LocalHangup => (HistoryEvent::Hangup, Detail::None),
        R::RemoteBusy => (HistoryEvent::Missed, Detail::Busy),
        R::InternalFailure | R::SignalingFailure | R::ConnectionFailure | R::Dropped | R::Other => {
            (HistoryEvent::Missed, Detail::Failed)
        }
        _ => (HistoryEvent::Missed, Detail::None),
    }
}

fn ended(core: &Rc<Core>, call_id: u64, reason: EndReason) {
    let now = now_ms();
    let active = {
        let mut active = core.calls.active.borrow_mut();
        if active.as_ref().is_some_and(|a| a.call.call_id == call_id) { active.take() } else { None }
    };
    let Some(mut a) = active else {
        // An offer the engine rejected (busy, too old, glare) never became the active call.
        let offer = core.calls.offers.borrow_mut().remove(&call_id);
        match offer {
            Some((call, _)) => {
                info!(call_id, reason = ?reason, "incoming call rejected");
                history::local_event(core, &call, HistoryEvent::Missed, Detail::None, None);
            }
            None => debug!(call_id, reason = ?reason, "a call that was not active ended"),
        }
        return;
    };
    let duration = (a.connected_at > 0).then(|| now - a.connected_at);
    a.state = "ended";
    a.reason = reason_of(reason, a.call.incoming, a.accepted, a.declined);
    info!(call_id, reason = a.reason, duration_s = duration.unwrap_or(0) / 1000, "call ended");
    let (event, detail) = history_of(reason, a.accepted);
    let call = a.call.clone();
    *core.calls.active.borrow_mut() = Some(a);
    emit(core);
    core.calls.active.borrow_mut().take();
    history::local_event(core, &call, event, detail, duration);
}

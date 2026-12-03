// SPDX-License-Identifier: AGPL-3.0-or-later
//! The call engine as the core uses it: RingRTC's call manager for 1:1 calls in `libsigmo-calls.so` (crate
//! `sigmo-calls-sys`, cargo feature `calls`). The core thread calls into it; its callbacks run on RingRTC's
//! threads and only put an `Event` into a channel that the core thread reads (they never block and never touch
//! the databases or presage).

use std::time::Duration;

use super::signaling::{HangupKind, Signal};

/// A TURN server for a call (from `/v2/calling/relays`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IceServer {
    pub username: String,
    pub password: String,
    /// Name for the TLS check of `urls` that carry an IP address; empty for URLs with a host name.
    pub hostname: String,
    pub urls: Vec<String>,
}

/// TURN servers as Signal Desktop hands them to RingRTC: the URLs with IP addresses (no DNS lookup) together with
/// the host name, then the URLs with host names.
pub fn ice_servers(relays: &[presage::libsignal_service::websocket::calling::TurnServer]) -> Vec<IceServer> {
    let mut out = Vec::new();
    for r in relays {
        if !r.urls_with_ips.is_empty() {
            out.push(IceServer {
                username: r.username.clone(),
                password: r.password.clone(),
                hostname: r.hostname.clone().unwrap_or_default(),
                urls: r.urls_with_ips.clone(),
            });
        }
        if !r.urls.is_empty() {
            out.push(IceServer {
                username: r.username.clone(),
                password: r.password.clone(),
                hostname: String::new(),
                urls: r.urls.clone(),
            });
        }
    }
    out
}

/// A received offer with what RingRTC needs to check it.
#[derive(Debug, Clone)]
pub struct Offer {
    pub video: bool,
    pub opaque: Vec<u8>,
    /// Time since the caller sent it; RingRTC drops offers that are too old.
    pub age: Duration,
    pub sender_device: u32,
    pub receiver_device: u32,
    /// Identity keys (32 bytes, without the key type) of the caller and of this account.
    pub sender_identity: Vec<u8>,
    pub receiver_identity: Vec<u8>,
}

/// Commands to the engine. Every method returns at once; results come back as `Event`s. Errors: `not_found`
/// when the engine has no such call, else the engine's message.
pub trait Engine {
    /// Starts an outgoing call; returns its call id. `Event::Start` follows.
    fn start(&self, peer: &str, video: bool, local_device: u32) -> anyhow::Result<u64>;
    /// Lets a started call (incoming or outgoing) go on, with the TURN servers for it; `low_data`: mobile data
    /// (lower bit rate).
    fn proceed(&self, call_id: u64, ice: Vec<IceServer>, low_data: bool) -> anyhow::Result<()>;
    fn accept(&self, call_id: u64) -> anyhow::Result<()>;
    /// Hangs up the active call (declines it when it is incoming and not accepted yet).
    fn hangup(&self) -> anyhow::Result<()>;
    fn set_mic(&self, on: bool) -> anyhow::Result<()>;
    fn set_video(&self, on: bool) -> anyhow::Result<()>;
    fn set_low_data(&self, low: bool) -> anyhow::Result<()>;
    fn received_offer(&self, peer: &str, call_id: u64, offer: Offer) -> anyhow::Result<()>;
    fn received_answer(&self, peer: &str, call_id: u64, sender_device: u32, opaque: Vec<u8>, sender_identity: Vec<u8>, receiver_identity: Vec<u8>) -> anyhow::Result<()>;
    fn received_ice(&self, peer: &str, call_id: u64, sender_device: u32, candidates: Vec<Vec<u8>>) -> anyhow::Result<()>;
    fn received_hangup(&self, peer: &str, call_id: u64, sender_device: u32, hangup: HangupKind) -> anyhow::Result<()>;
    fn received_busy(&self, peer: &str, call_id: u64, sender_device: u32) -> anyhow::Result<()>;
    /// The signaling message of `Event::Send` went out (or could not be sent); RingRTC sends the next one only
    /// after this.
    fn message_sent(&self, call_id: u64, ok: bool) -> anyhow::Result<()>;
}

/// A change of a call during its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Incoming: it rings here; outgoing: it rings at the callee.
    Ringing,
    /// Accepted and media connected, also after reconnecting.
    Connected,
    /// The connection was lost, ICE tries again.
    Reconnecting,
}

/// Why a call ended, or why an incoming offer did not become a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    LocalHangup,
    /// Before connecting: the callee declined (outgoing) or the caller gave up (incoming).
    RemoteHangup,
    RemoteNeedPermission,
    AcceptedElsewhere,
    DeclinedElsewhere,
    BusyElsewhere,
    RemoteBusy,
    Glare,
    Recall,
    Timeout,
    InternalFailure,
    SignalingFailure,
    ConnectionFailure,
    Dropped,
    Other,
    /// An offer that was too old when it arrived.
    OfferExpired,
    /// An offer during another call: RingRTC answered busy.
    OfferWhileActive,
    /// An offer that collided with our own call to the same person.
    OfferGlare,
}

/// What the engine reports, in the order it happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A call was created (outgoing: after `start`; incoming: after a valid offer) and waits for `proceed`.
    Start { peer: String, call_id: u64, outgoing: bool, video: bool },
    /// A signaling message to send to the peer, to one of its devices or (`None`) all of them.
    Send { peer: String, call_id: u64, device: Option<u32>, signal: Signal },
    State { call_id: u64, state: State },
    Ended { call_id: u64, reason: EndReason },
    /// The peer's microphone is on (`audio`) or its camera sends (`video`).
    RemoteMedia { peer: String, video: bool, enabled: bool },
    /// The media of the active call go through a TURN server (or no longer do).
    Relayed { relayed: bool },
}

/// The engine of this build for the account `me`, with its events sent to `events` (`demo`: the core runs in
/// demo mode). Without the `calls` feature there is none.
#[cfg(not(feature = "calls"))]
pub fn create(_events: tokio::sync::mpsc::UnboundedSender<Event>, _me: uuid::Uuid, _demo: bool) -> anyhow::Result<Box<dyn Engine>> {
    anyhow::bail!("calls_unavailable")
}

/// Whether this build can make calls and the calling library loads.
#[cfg(not(feature = "calls"))]
pub fn library_available() -> bool {
    false
}

#[cfg(feature = "calls")]
pub use super::sys::{create, library_available};

#[cfg(test)]
mod tests {
    use super::*;
    use presage::libsignal_service::websocket::calling::TurnServer;

    #[test]
    fn turn_servers_with_ips_come_first() {
        let relay = TurnServer {
            username: "u".into(),
            password: "p".into(),
            ttl_seconds: 86400,
            urls: vec!["turn:turn.example:3478".into()],
            urls_with_ips: vec!["turn:192.0.2.1:3478".into()],
            hostname: Some("turn.example".into()),
        };
        let list = ice_servers(&[relay]);
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].hostname.as_str(), list[0].urls[0].as_str()), ("turn.example", "turn:192.0.2.1:3478"));
        assert_eq!((list[1].hostname.as_str(), list[1].urls[0].as_str()), ("", "turn:turn.example:3478"));
        assert!(ice_servers(&[]).is_empty());
    }
}

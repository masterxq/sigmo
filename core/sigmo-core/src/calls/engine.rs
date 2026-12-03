// SPDX-License-Identifier: AGPL-3.0-or-later
//! The call engine as the core uses it: RingRTC's call manager for 1:1 and group calls in `libsigmo-calls.so` (crate
//! `sigmo-calls-sys`, cargo feature `calls`). The core thread calls into it; its callbacks run on RingRTC's
//! threads and only put an `Event` into a channel that the core thread reads (they never block and never touch
//! the databases or presage).

use std::time::Duration;

use uuid::Uuid;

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
    /// (lower bit rate); `relay_only`: media only through the TURN servers, the other side does not learn this
    /// device's IP address (RingRTC's `hide_ip`).
    fn proceed(&self, call_id: u64, ice: Vec<IceServer>, low_data: bool, relay_only: bool) -> anyhow::Result<()>;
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

    // Group calls (see `GroupEvent`). Engines without them answer `not_supported`.

    /// An opaque call message (group calls, rings) from `sender`'s device; `age`: since it was sent.
    fn received_call_message(&self, _sender: Uuid, _sender_device: u32, _local_device: u32, _message: Vec<u8>, _age: Duration) -> anyhow::Result<()> {
        anyhow::bail!("not_supported")
    }
    /// The answer to `GroupEvent::Http`: status and body, None when the request failed.
    fn http_response(&self, _request_id: u32, _response: Option<(u16, Vec<u8>)>) -> anyhow::Result<()> {
        anyhow::bail!("not_supported")
    }
    /// Asks the SFU who is in the call of the group whose membership `proof` is given; `GroupEvent::PeekResult`.
    fn group_peek(&self, _request_id: u32, _sfu_url: &str, _proof: Vec<u8>, _members: Vec<GroupMember>) -> anyhow::Result<()> {
        anyhow::bail!("not_supported")
    }
    /// Creates the client of the group's call (group id: 32 bytes); audio levels every `levels_ms`.
    fn group_create(&self, _group_id: &[u8], _sfu_url: &str, _levels_ms: u32) -> anyhow::Result<u32> {
        anyhow::bail!("not_supported")
    }
    fn group_connect(&self, _client: u32) -> anyhow::Result<()> {
        anyhow::bail!("not_supported")
    }
    fn group_join(&self, _client: u32) -> anyhow::Result<()> {
        anyhow::bail!("not_supported")
    }
    /// Leaves the call; `GroupEvent::Ended` follows, then the client is deleted.
    fn group_disconnect(&self, _client: u32) -> anyhow::Result<()> {
        anyhow::bail!("not_supported")
    }
    fn group_delete(&self, _client: u32) -> anyhow::Result<()> {
        anyhow::bail!("not_supported")
    }
    /// Lets the call ring at the other members (only when this device starts the call).
    fn group_ring(&self, _client: u32) -> anyhow::Result<()> {
        anyhow::bail!("not_supported")
    }
    fn group_set_proof(&self, _client: u32, _proof: Vec<u8>) -> anyhow::Result<()> {
        anyhow::bail!("not_supported")
    }
    fn group_set_members(&self, _client: u32, _members: Vec<GroupMember>) -> anyhow::Result<()> {
        anyhow::bail!("not_supported")
    }
    /// The sizes in which the participants are shown; the SFU sends matching video.
    fn group_request_video(&self, _client: u32, _requests: Vec<VideoRequest>, _speaker_height: u16) -> anyhow::Result<()> {
        anyhow::bail!("not_supported")
    }
    /// Ends a ring here and tells our other devices (`reason` None: silently).
    fn cancel_group_ring(&self, _group_id: &[u8], _ring_id: i64, _reason: Option<RingCancel>) -> anyhow::Result<()> {
        anyhow::bail!("not_supported")
    }
    /// The demo SFU: a moving test picture of `width` x `height` as the received video of the device `demux_id`
    /// (0 x 0: none).
    fn video_test_remote(&self, _demux_id: u32, _width: u32, _height: u32) -> anyhow::Result<()> {
        anyhow::bail!("not_supported")
    }
}

/// A member of a group for RingRTC: the ACI and the member's id in the group (the ACI encrypted with the group's
/// secret parameters, as in the group state).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupMember {
    pub aci: Uuid,
    pub member_id: Vec<u8>,
}

/// What a peek shows of a group call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Peek {
    /// Devices in the call: demux id and the person (None when RingRTC cannot tell who).
    pub devices: Vec<(u32, Option<Uuid>)>,
    /// Devices waiting to be let in (call links only).
    pub pending: usize,
    pub creator: Option<Uuid>,
    /// The call's era (None: no call).
    pub era: Option<String>,
    pub max_devices: Option<u32>,
}

/// Another device in the joined group call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDevice {
    pub demux_id: u32,
    pub aci: Option<Uuid>,
    /// None: not known yet (no heartbeat).
    pub audio_muted: Option<bool>,
    pub video_muted: Option<bool>,
    pub presenting: Option<bool>,
    /// When it joined and when it last became the main speaker (ms, 0 = never).
    pub added_ms: u64,
    pub speaker_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    NotConnected,
    Connecting,
    Connected,
    Reconnecting,
}

/// Join state with this device's demux id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    NotJoined,
    Joining,
    Pending(u32),
    Joined(u32),
}

/// What happened to a ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingUpdate {
    Requested,
    Expired,
    AcceptedElsewhere,
    DeclinedElsewhere,
    /// RingRTC answered busy itself (another call is active).
    BusyLocally,
    BusyElsewhere,
    CancelledByRinger,
}

/// Why a ring is ended here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingCancel {
    Declined,
    Busy,
}

/// Why a group call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupEnd {
    /// We left (`group_disconnect`).
    Left,
    ServerEnded,
    Denied,
    Removed,
    /// Another call is active.
    Busy,
    Full,
    ConnectionFailed,
    JoinFailed,
    Other,
}

/// An HTTP request of the engine to the SFU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: reqwest::Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

/// The video size wanted of one participant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoRequest {
    pub demux_id: u32,
    pub width: u16,
    pub height: u16,
}

/// What the engine reports about group calls; `client` is the group call client of `group_create`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupEvent {
    /// Send an opaque call message to one account.
    SendMessage { recipient: Uuid, message: Vec<u8>, urgent: bool },
    /// Send an opaque call message to all members of the group (group id), or only to `recipients`.
    SendToGroup { group: Vec<u8>, message: Vec<u8>, urgent: bool, recipients: Vec<Uuid> },
    /// Make the request and answer with `Engine::http_response`.
    Http { request_id: u32, request: HttpRequest },
    /// The client needs the membership proof (`group_set_proof`) or the member list (`group_set_members`).
    NeedsProof { client: u32 },
    NeedsMembers { client: u32 },
    Connection { client: u32, state: Connection },
    Join { client: u32, state: Join },
    /// All other devices in the call.
    Devices { client: u32, devices: Vec<RemoteDevice> },
    Peek { client: u32, peek: Peek },
    /// Answer to `group_peek`: the peek or the HTTP status of the failure.
    PeekResult { request_id: u32, result: Result<Peek, u16> },
    Ended { client: u32, reason: GroupEnd },
    Ring { group: Vec<u8>, ring_id: i64, sender: Uuid, update: RingUpdate },
    /// Audio levels (0 to 32767) of the microphone and of the other devices by demux id.
    Levels { client: u32, own: u16, levels: Vec<(u32, u16)> },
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
    Group(GroupEvent),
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

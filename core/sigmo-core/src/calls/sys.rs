// SPDX-License-Identifier: AGPL-3.0-or-later
//! The engine of builds with the `calls` feature: `libsigmo_calls.so` through `sigmo-calls-sys`. Its events
//! arrive on RingRTC's threads; the handler only translates them and puts them into the core's channel.

use std::time::Duration;

use anyhow::{anyhow, Result};
use sigmo_calls_sys as sys;
use tokio::sync::mpsc::UnboundedSender;
use tracing::{debug, error, trace, warn};
use uuid::Uuid;

use super::engine::{
    Connection, EndReason, Engine, Event, GroupEnd, GroupEvent, GroupMember, HttpRequest, IceServer, Join, Offer, Peek,
    RemoteDevice, RingCancel, RingUpdate, State, VideoRequest,
};
use super::signaling::{HangupKind, Signal};

/// The main engine of the process (the C++ side sends and shows video through it). Its audio is the audio devices,
/// in demo mode a tone (the demo partner is in the same process; nothing plays or records). `SIGMO_CALLS_AUDIO`
/// overrides it: `tone` (tests without audio devices) or `devices`.
pub fn create(events: UnboundedSender<Event>, me: Uuid, demo: bool) -> Result<Box<dyn Engine>> {
    route_library_log();
    let tone = match std::env::var("SIGMO_CALLS_AUDIO").as_deref() {
        Ok("tone") => true,
        Ok("devices") => false,
        _ => demo,
    };
    let audio = if tone { sys::Audio::Tone { hz: 660 } } else { sys::Audio::Devices };
    // Tests without a camera: SIGMO_CALLS_CAMERA=pattern sends the library's moving test picture.
    let camera = match std::env::var("SIGMO_CALLS_CAMERA").as_deref() {
        Ok("pattern") => sys::Camera::Pattern,
        _ => sys::Camera::Frames,
    };
    let config = sys::EngineConfig { audio, camera, main: true, field_trials: String::new() };
    Ok(Box::new(SysEngine::new(&config, events, me)?))
}

/// Whether the calling library can be used in this process (loads it at the first call).
pub fn library_available() -> bool {
    sys::available().is_ok()
}

/// An engine of `libsigmo_calls.so` with the core's view of it.
pub struct SysEngine(sys::Engine);

impl SysEngine {
    pub fn new(config: &sys::EngineConfig, events: UnboundedSender<Event>, me: Uuid) -> Result<Self> {
        let engine = sys::Engine::new(config, move |ev| {
            if let Some(ev) = translate(ev) {
                // The core thread is gone only while the process ends.
                let _ = events.send(ev);
            }
        })
        .map_err(error)?;
        engine.set_self_uuid(me.as_bytes()).map_err(error)?;
        Ok(Self(engine))
    }
}

/// `calls_unavailable` when the library is missing, `not_found` for an unknown call, else the library's error.
fn error(e: sys::Error) -> anyhow::Error {
    match e {
        sys::Error::Unavailable(why) => anyhow!("calls_unavailable: {why}"),
        sys::Error::NoCall => anyhow!("not_found"),
        other => anyhow!("{other}"),
    }
}

/// The library logs through the core's log (target `sigmo_core::calls::library`): warnings and errors as such,
/// its informational lines (several hundred per call) at debug, once that target logs debug. Once per process.
fn route_library_log() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let max = if tracing::enabled!(target: "sigmo_core::calls::library", tracing::Level::TRACE) {
            sys::LogLevel::Debug
        } else if tracing::enabled!(target: "sigmo_core::calls::library", tracing::Level::DEBUG) {
            sys::LogLevel::Info
        } else {
            sys::LogLevel::Warn
        };
        let result = sys::set_logger(
            |level, target, message| match (level, redact(message)) {
                (sys::LogLevel::Error, m) => error!(target: "sigmo_core::calls::library", module = target, "{m}"),
                (sys::LogLevel::Warn, m) => warn!(target: "sigmo_core::calls::library", module = target, "{m}"),
                (sys::LogLevel::Info, m) => debug!(target: "sigmo_core::calls::library", module = target, "{m}"),
                (sys::LogLevel::Debug | sys::LogLevel::Trace, m) => {
                    trace!(target: "sigmo_core::calls::library", module = target, "{m}")
                }
            },
            max,
        );
        if let Err(e) = result {
            debug!(error = %e, "no log of the calling library");
        }
    });
}

/// A log line of the library without IP addresses: WebRTC only hides the last part of them (ICE candidates,
/// network interfaces). An IPv4 address is four numbers with dots, an IPv6 address three or more hexadecimal
/// groups with colons (also when WebRTC replaced some by `x`) that has letters, a `::` or all eight groups.
fn redact(line: &str) -> std::borrow::Cow<'_, str> {
    fn hex_group(g: &str) -> bool {
        (1..=4).contains(&g.len()) && g.chars().all(|c| c.is_ascii_hexdigit()) || g == "x"
    }
    fn ipv4(g: &str) -> bool {
        let parts: Vec<&str> = g.split('.').collect();
        parts.len() == 4 && parts[..3].iter().all(|p| (1..=3).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit()))
    }
    fn redact_token(t: &str) -> Option<String> {
        let groups: Vec<&str> = t.split(':').collect();
        let mut out = Vec::new();
        let mut i = 0;
        let mut changed = false;
        while i < groups.len() {
            let run = groups[i..].iter().take_while(|g| hex_group(g) || g.is_empty()).count();
            // Plain numbers with colons are ports and counters; an address has letters, masked groups, a `::`
            // (two empty groups in a row, or one inside) or eight groups.
            let part = &groups[i..i + run];
            let letters = part.iter().any(|g| g.chars().any(|c| c.is_ascii_alphabetic()));
            let compressed = part.windows(2).any(|w| w[0].is_empty() && w[1].is_empty())
                || part.len() > 2 && part[1..part.len() - 1].iter().any(|g| g.is_empty());
            if run >= 3 && (letters || compressed || run >= 8) {
                out.push("[ip]");
                i += run;
                changed = true;
            } else if ipv4(groups[i]) {
                out.push("[ip]");
                i += 1;
                changed = true;
            } else {
                out.push(groups[i]);
                i += 1;
            }
        }
        changed.then(|| out.join(":"))
    }
    let mut result = String::new();
    let mut last = 0;
    let mut changed = false;
    let is_part = |c: char| c.is_ascii_alphanumeric() || c == ':' || c == '.';
    let mut chars = line.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if !is_part(c) {
            continue;
        }
        let mut end = start + c.len_utf8();
        while let Some(&(i, c)) = chars.peek() {
            if !is_part(c) {
                break;
            }
            end = i + c.len_utf8();
            chars.next();
        }
        if let Some(r) = redact_token(&line[start..end]) {
            result.push_str(&line[last..start]);
            result.push_str(&r);
            last = end;
            changed = true;
        }
    }
    if !changed {
        return std::borrow::Cow::Borrowed(line);
    }
    result.push_str(&line[last..]);
    std::borrow::Cow::Owned(result)
}

fn media(video: bool) -> sys::Media {
    if video { sys::Media::Video } else { sys::Media::Audio }
}

fn hangup_to_sys(h: HangupKind) -> (sys::HangupType, Option<u32>) {
    match h {
        HangupKind::Normal => (sys::HangupType::Normal, None),
        HangupKind::AcceptedOnAnotherDevice(d) => (sys::HangupType::Accepted, Some(d)),
        HangupKind::DeclinedOnAnotherDevice(d) => (sys::HangupType::Declined, Some(d)),
        HangupKind::BusyOnAnotherDevice(d) => (sys::HangupType::Busy, Some(d)),
        HangupKind::NeedPermission(d) => (sys::HangupType::NeedPermission, d),
    }
}

fn hangup_from_sys(kind: sys::HangupType, device: Option<u32>) -> HangupKind {
    let d = device.unwrap_or(0);
    match kind {
        sys::HangupType::Normal => HangupKind::Normal,
        sys::HangupType::Accepted => HangupKind::AcceptedOnAnotherDevice(d),
        sys::HangupType::Declined => HangupKind::DeclinedOnAnotherDevice(d),
        sys::HangupType::Busy => HangupKind::BusyOnAnotherDevice(d),
        sys::HangupType::NeedPermission => HangupKind::NeedPermission(device),
    }
}

pub(crate) fn signal_from_sys(s: sys::Signal) -> Signal {
    match s {
        sys::Signal::Offer { media, opaque } => Signal::Offer { video: media == sys::Media::Video, opaque },
        sys::Signal::Answer { opaque } => Signal::Answer { opaque },
        sys::Signal::Ice { candidates } => Signal::Ice { candidates },
        sys::Signal::Hangup { kind, device_id } => Signal::Hangup(hangup_from_sys(kind, device_id)),
        sys::Signal::Busy => Signal::Busy,
    }
}

/// An event of the library as the core sees it (on RingRTC's thread: no locks, no blocking).
pub(crate) fn translate(ev: sys::Event) -> Option<Event> {
    Some(match ev {
        sys::Event::Send { peer, call_id, device_id, signal } => {
            Event::Send { peer, call_id, device: device_id, signal: signal_from_sys(signal) }
        }
        sys::Event::State { peer, call_id, state } => match state {
            sys::CallState::Incoming(m) => Event::Start { peer, call_id, outgoing: false, video: m == sys::Media::Video },
            sys::CallState::Outgoing(m) => Event::Start { peer, call_id, outgoing: true, video: m == sys::Media::Video },
            sys::CallState::Ringing => Event::State { call_id, state: State::Ringing },
            sys::CallState::Connected => Event::State { call_id, state: State::Connected },
            sys::CallState::Reconnecting => Event::State { call_id, state: State::Reconnecting },
            sys::CallState::Ended(r) => Event::Ended { call_id, reason: end_reason(r) },
            sys::CallState::Rejected(r) => Event::Ended {
                call_id,
                reason: match r {
                    sys::RejectReason::OfferExpired => EndReason::OfferExpired,
                    sys::RejectReason::WhileActive => EndReason::OfferWhileActive,
                    sys::RejectReason::GlareFailure | sys::RejectReason::OfferWithGlare => EndReason::OfferGlare,
                },
            },
            sys::CallState::Concluded => return None,
        },
        sys::Event::RemoteMedia { peer, kind, enabled } => match kind {
            sys::RemoteMedia::Audio => Event::RemoteMedia { peer, video: false, enabled },
            sys::RemoteMedia::Video => Event::RemoteMedia { peer, video: true, enabled },
            sys::RemoteMedia::Screen => return None,
        },
        sys::Event::NetworkRoute { local_relayed, remote_relayed, .. } => {
            Event::Relayed { relayed: local_relayed || remote_relayed }
        }
        sys::Event::SendCallMessage { recipient_uuid, message, urgent } => Event::Group(GroupEvent::SendMessage {
            recipient: Uuid::from_slice(&recipient_uuid).ok()?,
            message,
            urgent,
        }),
        sys::Event::Group(g) => Event::Group(translate_group(g)?),
        // Audio levels and bandwidth hints of 1:1 calls are not used.
        sys::Event::AudioLevels { .. } | sys::Event::LowBandwidthForVideo { .. } => return None,
    })
}

fn peek_of(p: sys::PeekInfo) -> Peek {
    Peek {
        devices: p.devices.into_iter().map(|(demux, user)| (demux, Uuid::from_slice(&user).ok())).collect(),
        pending: p.pending_count,
        creator: Uuid::from_slice(&p.creator).ok(),
        era: p.era_id,
        max_devices: (p.max_devices > 0).then_some(p.max_devices),
    }
}

/// A group call event of the library as the core sees it.
pub(crate) fn translate_group(g: sys::GroupEvent) -> Option<GroupEvent> {
    use sys::GroupEvent as G;
    Some(match g {
        G::SendToGroup { group_id, message, urgent, recipients } => GroupEvent::SendToGroup {
            group: group_id,
            message,
            urgent,
            recipients: recipients.iter().filter_map(|r| Uuid::from_slice(r).ok()).collect(),
        },
        G::Http { request_id, request } => GroupEvent::Http {
            request_id,
            request: HttpRequest {
                method: match request.method {
                    sys::HttpMethod::Get => reqwest::Method::GET,
                    sys::HttpMethod::Put => reqwest::Method::PUT,
                    sys::HttpMethod::Post => reqwest::Method::POST,
                    sys::HttpMethod::Delete => reqwest::Method::DELETE,
                },
                url: request.url,
                headers: request.headers,
                body: request.body,
            },
        },
        G::RequestMembershipProof { client } => GroupEvent::NeedsProof { client },
        G::RequestMembers { client } => GroupEvent::NeedsMembers { client },
        G::Connection { client, state } => GroupEvent::Connection {
            client,
            state: match state {
                sys::ConnectionState::NotConnected => Connection::NotConnected,
                sys::ConnectionState::Connecting => Connection::Connecting,
                sys::ConnectionState::Connected => Connection::Connected,
                sys::ConnectionState::Reconnecting => Connection::Reconnecting,
            },
        },
        G::Join { client, state } => GroupEvent::Join {
            client,
            state: match state {
                sys::JoinState::NotJoined => Join::NotJoined,
                sys::JoinState::Joining => Join::Joining,
                sys::JoinState::Pending(d) => Join::Pending(d),
                sys::JoinState::Joined(d) => Join::Joined(d),
            },
        },
        G::RemoteDevices { client, devices } => GroupEvent::Devices {
            client,
            devices: devices
                .into_iter()
                .map(|d| RemoteDevice {
                    demux_id: d.demux_id,
                    aci: Uuid::from_slice(&d.user_id).ok(),
                    audio_muted: d.audio_muted,
                    video_muted: d.video_muted,
                    presenting: d.presenting.or(d.sharing_screen),
                    added_ms: d.added_time_ms,
                    speaker_ms: d.speaker_time_ms,
                })
                .collect(),
        },
        G::PeekChanged { client, peek } => GroupEvent::Peek { client, peek: peek_of(peek) },
        G::PeekResult { request_id, result } => GroupEvent::PeekResult { request_id, result: result.map(peek_of) },
        G::Ended { client, reason } => GroupEvent::Ended {
            client,
            reason: match reason {
                sys::GroupEndReason::Left => GroupEnd::Left,
                sys::GroupEndReason::ServerEnded => GroupEnd::ServerEnded,
                sys::GroupEndReason::Denied => GroupEnd::Denied,
                sys::GroupEndReason::Removed => GroupEnd::Removed,
                sys::GroupEndReason::Busy => GroupEnd::Busy,
                sys::GroupEndReason::Full => GroupEnd::Full,
                sys::GroupEndReason::ConnectionFailed => GroupEnd::ConnectionFailed,
                sys::GroupEndReason::JoinFailed => GroupEnd::JoinFailed,
                sys::GroupEndReason::Other => GroupEnd::Other,
            },
        },
        G::Ring { group_id, ring_id, sender, update } => GroupEvent::Ring {
            group: group_id,
            ring_id,
            sender: Uuid::from_slice(&sender).ok()?,
            update: match update {
                sys::RingUpdate::Requested => RingUpdate::Requested,
                sys::RingUpdate::Expired => RingUpdate::Expired,
                sys::RingUpdate::AcceptedElsewhere => RingUpdate::AcceptedElsewhere,
                sys::RingUpdate::DeclinedElsewhere => RingUpdate::DeclinedElsewhere,
                sys::RingUpdate::BusyLocally => RingUpdate::BusyLocally,
                sys::RingUpdate::BusyElsewhere => RingUpdate::BusyElsewhere,
                sys::RingUpdate::Cancelled => RingUpdate::CancelledByRinger,
            },
        },
        G::AudioLevels { client, captured, levels } => GroupEvent::Levels { client, own: captured, levels },
    })
}

fn members_to_sys(members: Vec<GroupMember>) -> Vec<sys::GroupMember> {
    members.into_iter().map(|m| sys::GroupMember { user_id: m.aci.as_bytes().to_vec(), member_id: m.member_id }).collect()
}

fn end_reason(r: sys::EndReason) -> EndReason {
    use sys::EndReason as S;
    match r {
        S::LocalHangup => EndReason::LocalHangup,
        S::RemoteHangup => EndReason::RemoteHangup,
        S::RemoteNeedPermission => EndReason::RemoteNeedPermission,
        S::AcceptedElsewhere => EndReason::AcceptedElsewhere,
        S::DeclinedElsewhere => EndReason::DeclinedElsewhere,
        S::BusyElsewhere => EndReason::BusyElsewhere,
        S::RemoteBusy => EndReason::RemoteBusy,
        S::Glare => EndReason::Glare,
        S::Recall => EndReason::Recall,
        S::Timeout => EndReason::Timeout,
        S::InternalFailure => EndReason::InternalFailure,
        S::SignalingFailure => EndReason::SignalingFailure,
        S::ConnectionFailure => EndReason::ConnectionFailure,
        S::Dropped => EndReason::Dropped,
        S::Other => EndReason::Other,
    }
}

impl Engine for SysEngine {
    fn start(&self, peer: &str, video: bool, local_device: u32) -> Result<u64> {
        self.0.start(peer, media(video), local_device).map_err(error)
    }

    fn proceed(&self, call_id: u64, ice: Vec<IceServer>, low_data: bool, relay_only: bool) -> Result<()> {
        let servers: Vec<sys::IceServer> = ice
            .into_iter()
            .map(|s| sys::IceServer { username: s.username, password: s.password, hostname: s.hostname, urls: s.urls })
            .collect();
        self.0.set_ice_servers(&servers).map_err(error)?;
        let mode = if low_data { sys::DataMode::Low } else { sys::DataMode::Normal };
        self.0.proceed(call_id, relay_only, mode, None).map_err(error)
    }

    fn accept(&self, call_id: u64) -> Result<()> {
        self.0.accept(call_id).map_err(error)
    }

    fn hangup(&self) -> Result<()> {
        self.0.hangup().map_err(error)
    }

    fn set_mic(&self, on: bool) -> Result<()> {
        self.0.set_audio_enabled(on).map_err(error)
    }

    fn set_video(&self, on: bool) -> Result<()> {
        self.0.set_video_enabled(on).map_err(error)
    }

    fn set_low_data(&self, low: bool) -> Result<()> {
        self.0.set_data_mode(if low { sys::DataMode::Low } else { sys::DataMode::Normal }).map_err(error)
    }

    fn received_offer(&self, peer: &str, call_id: u64, offer: Offer) -> Result<()> {
        self.0
            .received_offer(&sys::ReceivedOffer {
                peer,
                sender_device_id: offer.sender_device,
                local_device_id: offer.receiver_device,
                age: offer.age,
                call_id,
                media: media(offer.video),
                opaque: &offer.opaque,
                sender_identity_key: &offer.sender_identity,
                local_identity_key: &offer.receiver_identity,
            })
            .map_err(error)
    }

    fn received_answer(&self, peer: &str, call_id: u64, sender_device: u32, opaque: Vec<u8>, sender_identity: Vec<u8>, receiver_identity: Vec<u8>) -> Result<()> {
        self.0
            .received_answer(&sys::ReceivedAnswer {
                peer,
                sender_device_id: sender_device,
                call_id,
                opaque: &opaque,
                sender_identity_key: &sender_identity,
                local_identity_key: &receiver_identity,
            })
            .map_err(error)
    }

    fn received_ice(&self, peer: &str, call_id: u64, sender_device: u32, candidates: Vec<Vec<u8>>) -> Result<()> {
        self.0.received_ice(peer, sender_device, call_id, &candidates).map_err(error)
    }

    fn received_hangup(&self, peer: &str, call_id: u64, sender_device: u32, hangup: HangupKind) -> Result<()> {
        let (kind, device) = hangup_to_sys(hangup);
        self.0.received_hangup(peer, sender_device, call_id, kind, device).map_err(error)
    }

    fn received_busy(&self, peer: &str, call_id: u64, sender_device: u32) -> Result<()> {
        self.0.received_busy(peer, sender_device, call_id).map_err(error)
    }

    fn message_sent(&self, call_id: u64, ok: bool) -> Result<()> {
        if ok { self.0.message_sent(call_id) } else { self.0.message_send_failed(call_id) }.map_err(error)
    }

    fn received_call_message(&self, sender: Uuid, sender_device: u32, local_device: u32, message: Vec<u8>, age: Duration) -> Result<()> {
        self.0.received_call_message(sender.as_bytes(), sender_device, local_device, &message, age).map_err(error)
    }

    fn http_response(&self, request_id: u32, response: Option<(u16, Vec<u8>)>) -> Result<()> {
        self.0.http_response(request_id, response.as_ref().map(|(s, b)| (*s, b.as_slice()))).map_err(error)
    }

    fn group_peek(&self, request_id: u32, sfu_url: &str, proof: Vec<u8>, members: Vec<GroupMember>) -> Result<()> {
        self.0.group_peek(request_id, sfu_url, &proof, &members_to_sys(members)).map_err(error)
    }

    fn group_create(&self, group_id: &[u8], sfu_url: &str, levels_ms: u32) -> Result<u32> {
        self.0.group_create(group_id, sfu_url, levels_ms).map_err(error)
    }

    fn group_connect(&self, client: u32) -> Result<()> {
        self.0.group_connect(client).map_err(error)
    }

    fn group_join(&self, client: u32) -> Result<()> {
        self.0.group_join(client).map_err(error)
    }

    fn group_disconnect(&self, client: u32) -> Result<()> {
        self.0.group_disconnect(client).map_err(error)
    }

    fn group_delete(&self, client: u32) -> Result<()> {
        self.0.group_delete(client).map_err(error)
    }

    fn group_ring(&self, client: u32) -> Result<()> {
        self.0.group_ring(client).map_err(error)
    }

    fn group_set_proof(&self, client: u32, proof: Vec<u8>) -> Result<()> {
        self.0.group_set_membership_proof(client, &proof).map_err(error)
    }

    fn group_set_members(&self, client: u32, members: Vec<GroupMember>) -> Result<()> {
        self.0.group_set_members(client, &members_to_sys(members)).map_err(error)
    }

    fn group_request_video(&self, client: u32, requests: Vec<VideoRequest>, speaker_height: u16) -> Result<()> {
        let requests: Vec<sys::VideoRequest> = requests
            .into_iter()
            .map(|r| sys::VideoRequest { demux_id: r.demux_id, width: r.width, height: r.height })
            .collect();
        self.0.group_request_video(client, &requests, speaker_height).map_err(error)
    }

    fn cancel_group_ring(&self, group_id: &[u8], ring_id: i64, reason: Option<RingCancel>) -> Result<()> {
        let reason = reason.map(|r| match r {
            RingCancel::Declined => sys::RingCancelReason::Declined,
            RingCancel::Busy => sys::RingCancelReason::Busy,
        });
        self.0.cancel_group_ring(group_id, ring_id, reason).map_err(error)
    }

    fn video_test_remote(&self, demux_id: u32, width: u32, height: u32) -> Result<()> {
        self.0.video_test_remote(demux_id, width, height).map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_events_become_core_events() {
        let peer = || "p".to_owned();
        let state = |state| sys::Event::State { peer: peer(), call_id: 3, state };
        assert_eq!(
            translate(state(sys::CallState::Incoming(sys::Media::Video))),
            Some(Event::Start { peer: peer(), call_id: 3, outgoing: false, video: true })
        );
        assert_eq!(translate(state(sys::CallState::Ringing)), Some(Event::State { call_id: 3, state: State::Ringing }));
        assert_eq!(
            translate(state(sys::CallState::Rejected(sys::RejectReason::WhileActive))),
            Some(Event::Ended { call_id: 3, reason: EndReason::OfferWhileActive })
        );
        assert_eq!(translate(state(sys::CallState::Concluded)), None);
        let route = sys::Event::NetworkRoute { peer: peer(), adapter: sys::Adapter::Wifi, local_relayed: false, remote_relayed: true };
        assert_eq!(translate(route), Some(Event::Relayed { relayed: true }));
        for h in [
            HangupKind::Normal,
            HangupKind::AcceptedOnAnotherDevice(2),
            HangupKind::DeclinedOnAnotherDevice(3),
            HangupKind::BusyOnAnotherDevice(4),
            HangupKind::NeedPermission(None),
            HangupKind::NeedPermission(Some(5)),
        ] {
            let (kind, device_id) = hangup_to_sys(h);
            assert_eq!(signal_from_sys(sys::Signal::Hangup { kind, device_id }), Signal::Hangup(h));
        }
    }

    #[test]
    fn library_log_without_addresses() {
        assert_eq!(
            redact("Port[3801:shared:1:0:host:Net[enp7s0:fdcd:3428:b03e:x:x:x:x:x/64:Unknown:id=4]]: STUN"),
            "Port[3801:shared:1:0:host:Net[enp7s0:[ip]/64:Unknown:id=4]]: STUN"
        );
        assert_eq!(redact("Cand[:1905:1:udp:2121:192.168.0.12:5000 typ host]"), "Cand[:1905:1:udp:2121:[ip]:5000 typ host]");
        assert_eq!(redact("Net[enp7s0:192.168.0.x/21:Unknown:id=1]"), "Net[enp7s0:[ip]/21:Unknown:id=1]");
        assert_eq!(redact("Ignore Mac based IP:2003:d5:b715:x:x:x:x:x"), "Ignore Mac based IP:[ip]");
        assert_eq!(redact("fe80::1%eth0"), "[ip]%eth0");
        // Addresses of digits only.
        assert_eq!(redact("Net[wlan0:2001:1234::5/64]"), "Net[wlan0:[ip]/64]");
        assert_eq!(redact("to 2003:1234:5678:9012:3456:7890:1234:5678 ok"), "to [ip] ok");
        assert_eq!(redact("::1"), "[ip]");
        let plain = "RingRTC v2.77.0 call_id: 0xe43e6ace2f316b4c rtt=1ms state: Ringing";
        assert!(matches!(redact(plain), std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn without_the_library_calls_are_unavailable() {
        if sys::available().is_ok() {
            return;
        }
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let err = create(tx, Uuid::new_v4(), false).err().expect("no engine without the library").to_string();
        assert!(err.starts_with("calls_unavailable"), "{err}");
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
//! Group calls through Signal's SFU (section "Group calls" of `include/sigmo_calls.h`). Like RingRTC's `electron.rs`
//! (AGPL-3.0-only, https://github.com/signalapp/ringrtc), which Signal Desktop uses: the caller makes the HTTP
//! requests of the SFU client, provides membership proof and member list on request, and gets every group update
//! as a callback; RingRTC's types cross the interface as numbers and bytes.

use std::ffi::{c_char, c_void, CString};
use std::time::Duration;

use ringrtc::core::call_manager::CreateGroupCallParams;
use ringrtc::core::group_call::{self, ConnectionState, JoinState, RemoteDeviceState, RingCancelReason, VideoRequest};
use ringrtc::lite::http;
use ringrtc::lite::sfu::{GroupMember, PeekInfo};
use ringrtc::native::{GroupUpdate, GroupUpdateHandler};
use ringrtc::webrtc::media::VideoSink;

use super::{
    str_arg, with_engine, Events, MainVideoSink, SigmoCallsBytes, SigmoCallsEngine, AUDIO_LEVELS_TICK_MS,
    ERR_FAILED, ERR_INVALID_ARGUMENT, ERR_NO_CALL, MAX_VIDEO_FPS, MAX_VIDEO_HEIGHT, MAX_VIDEO_WIDTH, OK,
};

// Sizes of video sent in group calls, as Signal Desktop.
pub(crate) const GROUP_MAX_VIDEO_WIDTH: u16 = 640;
pub(crate) const GROUP_MAX_VIDEO_HEIGHT: u16 = 480;

#[repr(C)]
pub struct SigmoCallsHttpHeader {
    name: *const c_char,
    value: *const c_char,
}

#[repr(C)]
pub struct SigmoCallsHttpRequest {
    method: i32,
    url: *const c_char,
    headers: *const SigmoCallsHttpHeader,
    header_count: usize,
    has_body: bool,
    body: SigmoCallsBytes,
}

#[repr(C)]
pub struct SigmoCallsGroupMember {
    user_id: SigmoCallsBytes,
    member_id: SigmoCallsBytes,
}

#[repr(C)]
pub struct SigmoCallsPeekDevice {
    demux_id: u32,
    user_id: SigmoCallsBytes,
}

#[repr(C)]
pub struct SigmoCallsPeekInfo {
    devices: *const SigmoCallsPeekDevice,
    device_count: usize,
    pending_count: usize,
    creator: SigmoCallsBytes,
    era_id: *const c_char,
    max_devices: u32,
}

#[repr(C)]
pub struct SigmoCallsRemoteDevice {
    demux_id: u32,
    user_id: SigmoCallsBytes,
    media_keys_received: bool,
    audio_muted: i8,
    video_muted: i8,
    presenting: i8,
    sharing_screen: i8,
    added_time_ms: u64,
    speaker_time_ms: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SigmoCallsAudioLevel {
    demux_id: u32,
    level: u16,
}

#[repr(C)]
pub struct SigmoCallsVideoRequest {
    demux_id: u32,
    width: u16,
    height: u16,
}

/// The callbacks of group calls in `SigmoCallsCallbacks`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GroupCallbacks {
    pub(crate) send_call_message_to_group:
        Option<unsafe extern "C" fn(*mut c_void, SigmoCallsBytes, SigmoCallsBytes, i32, *const SigmoCallsBytes, usize)>,
    pub(crate) http_request: Option<unsafe extern "C" fn(*mut c_void, u32, *const SigmoCallsHttpRequest)>,
    pub(crate) group_request_membership_proof: Option<unsafe extern "C" fn(*mut c_void, u32)>,
    pub(crate) group_request_members: Option<unsafe extern "C" fn(*mut c_void, u32)>,
    pub(crate) group_connection_state: Option<unsafe extern "C" fn(*mut c_void, u32, i32)>,
    pub(crate) group_join_state: Option<unsafe extern "C" fn(*mut c_void, u32, i32, u32)>,
    pub(crate) group_remote_devices: Option<unsafe extern "C" fn(*mut c_void, u32, *const SigmoCallsRemoteDevice, usize)>,
    pub(crate) group_peek_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *const SigmoCallsPeekInfo)>,
    pub(crate) peek_result: Option<unsafe extern "C" fn(*mut c_void, u32, u16, *const SigmoCallsPeekInfo)>,
    pub(crate) group_ended: Option<unsafe extern "C" fn(*mut c_void, u32, i32)>,
    pub(crate) group_ring: Option<unsafe extern "C" fn(*mut c_void, SigmoCallsBytes, i64, SigmoCallsBytes, i32)>,
    pub(crate) group_audio_levels:
        Option<unsafe extern "C" fn(*mut c_void, u32, u16, *const SigmoCallsAudioLevel, usize)>,
}

/// SIGMO_CALLS_GROUP_END_* of a group call's end reason.
fn group_end_reason(reason: ringrtc::common::CallEndReason) -> i32 {
    use ringrtc::common::CallEndReason as R;
    match reason {
        R::DeviceExplicitlyDisconnected => 0,
        R::ServerExplicitlyDisconnected => 1,
        R::DeniedRequestToJoinCall => 2,
        R::RemovedFromCall => 3,
        R::CallManagerIsBusy => 4,
        R::HasMaxDevices => 5,
        R::IceFailedWhileConnecting | R::IceFailedAfterConnected => 6,
        R::SfuClientFailedToJoin => 7,
        _ => 8,
    }
}

fn tri(value: Option<bool>) -> i8 {
    match value {
        None => -1,
        Some(false) => 0,
        Some(true) => 1,
    }
}

fn millis(t: std::time::SystemTime) -> u64 {
    t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Runs `f` with `peek` as the C structure; everything it points to lives during the call.
fn with_peek(peek: &PeekInfo, f: impl FnOnce(*const SigmoCallsPeekInfo)) {
    let devices: Vec<SigmoCallsPeekDevice> = peek
        .devices
        .iter()
        .map(|d| SigmoCallsPeekDevice {
            demux_id: d.demux_id,
            user_id: SigmoCallsBytes::of(d.user_id.as_deref().unwrap_or_default()),
        })
        .collect();
    let era = peek.era_id.as_deref().map(|e| CString::new(e).unwrap_or_default());
    let info = SigmoCallsPeekInfo {
        devices: devices.as_ptr(),
        device_count: devices.len(),
        pending_count: peek.pending_devices.len(),
        creator: SigmoCallsBytes::of(peek.creator.as_deref().unwrap_or_default()),
        era_id: era.as_ref().map_or(std::ptr::null(), |e| e.as_ptr()),
        max_devices: peek.max_devices.unwrap_or(0),
    };
    f(&info);
}

fn remote_device(d: &RemoteDeviceState) -> SigmoCallsRemoteDevice {
    SigmoCallsRemoteDevice {
        demux_id: d.demux_id,
        user_id: SigmoCallsBytes::of(&d.user_id),
        media_keys_received: d.media_keys_received,
        audio_muted: tri(d.heartbeat_state.audio_muted),
        video_muted: tri(d.heartbeat_state.video_muted),
        presenting: tri(d.heartbeat_state.presenting),
        sharing_screen: tri(d.heartbeat_state.sharing_screen),
        added_time_ms: millis(d.added_time),
        speaker_time_ms: d.speaker_time.map_or(0, millis),
    }
}

impl GroupUpdateHandler for Events {
    fn handle_group_update(&self, update: GroupUpdate) -> ringrtc::common::Result<()> {
        self.0.with(|cb, user_data| {
            let g = &cb.group;
            // SAFETY (all calls below): the caller's functions and data; everything passed lives during the call.
            unsafe {
                match update {
                    GroupUpdate::RequestMembershipProof(client) => {
                        if let Some(f) = g.group_request_membership_proof {
                            f(user_data, client)
                        }
                    }
                    GroupUpdate::RequestGroupMembers(client) => {
                        if let Some(f) = g.group_request_members {
                            f(user_data, client)
                        }
                    }
                    GroupUpdate::ConnectionStateChanged(client, state) => {
                        if let Some(f) = g.group_connection_state {
                            let state = match state {
                                ConnectionState::NotConnected => 0,
                                ConnectionState::Connecting => 1,
                                ConnectionState::Connected => 2,
                                ConnectionState::Reconnecting => 3,
                            };
                            f(user_data, client, state)
                        }
                    }
                    GroupUpdate::JoinStateChanged(client, state) => {
                        if let Some(f) = g.group_join_state {
                            let (state, demux_id) = match state {
                                JoinState::NotJoined(_) => (0, 0),
                                JoinState::Joining => (1, 0),
                                JoinState::Pending(d) => (2, d),
                                JoinState::Joined(d) => (3, d),
                            };
                            f(user_data, client, state, demux_id)
                        }
                    }
                    GroupUpdate::RemoteDeviceStatesChanged(client, devices) => {
                        if let Some(f) = g.group_remote_devices {
                            let list: Vec<SigmoCallsRemoteDevice> = devices.iter().map(remote_device).collect();
                            f(user_data, client, list.as_ptr(), list.len())
                        }
                    }
                    GroupUpdate::PeekChanged { client_id, peek_info } => {
                        if let Some(f) = g.group_peek_changed {
                            with_peek(&peek_info, |p| f(user_data, client_id, p))
                        }
                    }
                    GroupUpdate::PeekResult { request_id, peek_result } => {
                        if let Some(f) = g.peek_result {
                            match peek_result {
                                Ok(peek) => with_peek(&peek, |p| f(user_data, request_id, 200, p)),
                                Err(status) => f(user_data, request_id, status.code, std::ptr::null()),
                            }
                        }
                    }
                    GroupUpdate::Ended(client, reason, _summary) => {
                        if let Some(f) = g.group_ended {
                            f(user_data, client, group_end_reason(reason))
                        }
                    }
                    GroupUpdate::Ring { group_id, ring_id, sender_id, update } => {
                        if let Some(f) = g.group_ring {
                            let ring_id: i64 = ring_id.into();
                            f(user_data, SigmoCallsBytes::of(&group_id), ring_id, SigmoCallsBytes::of(&sender_id), update as i32)
                        }
                    }
                    GroupUpdate::AudioLevels(client, captured, received) => {
                        if let Some(f) = g.group_audio_levels {
                            let list: Vec<SigmoCallsAudioLevel> = received
                                .iter()
                                .map(|l| SigmoCallsAudioLevel { demux_id: l.demux_id, level: l.level })
                                .collect();
                            f(user_data, client, captured, list.as_ptr(), list.len())
                        }
                    }
                    // Reactions, raised hands, remote muting, speech events and statistics are not used.
                    GroupUpdate::NetworkRouteChanged(..)
                    | GroupUpdate::LowBandwidthForVideo { .. }
                    | GroupUpdate::Reactions(..)
                    | GroupUpdate::RaisedHands(..)
                    | GroupUpdate::RtcStatsReportComplete { .. }
                    | GroupUpdate::SpeechEvent(..)
                    | GroupUpdate::RemoteMute { .. }
                    | GroupUpdate::ObservedRemoteMute { .. } => {}
                }
            }
        });
        Ok(())
    }
}

impl http::Delegate for Events {
    fn send_request(&self, request_id: u32, request: http::Request) {
        let url = CString::new(request.url).unwrap_or_default();
        let headers: Vec<(CString, CString)> = request
            .headers
            .iter()
            .map(|(k, v)| (CString::new(k.as_str()).unwrap_or_default(), CString::new(v.as_str()).unwrap_or_default()))
            .collect();
        let c_headers: Vec<SigmoCallsHttpHeader> =
            headers.iter().map(|(k, v)| SigmoCallsHttpHeader { name: k.as_ptr(), value: v.as_ptr() }).collect();
        let c_request = SigmoCallsHttpRequest {
            method: request.method as i32,
            url: url.as_ptr(),
            headers: c_headers.as_ptr(),
            header_count: c_headers.len(),
            has_body: request.body.is_some(),
            body: SigmoCallsBytes::of(request.body.as_deref().unwrap_or_default()),
        };
        let mut delivered = false;
        self.0.with(|cb, user_data| {
            if let Some(f) = cb.group.http_request {
                delivered = true;
                // SAFETY: the request and everything it points to live during the call.
                unsafe { f(user_data, request_id, &c_request) };
            }
        });
        if !delivered {
            warn!("HTTP request {request_id} of RingRTC dropped: no handler");
        }
    }
}

impl Events {
    pub(crate) fn send_to_group(
        &self,
        group_id: &[u8],
        message: &[u8],
        urgency: group_call::SignalingMessageUrgency,
        recipients: &[Vec<u8>],
    ) {
        let urgency = match urgency {
            group_call::SignalingMessageUrgency::Droppable => 0,
            group_call::SignalingMessageUrgency::HandleImmediately => 1,
        };
        let list: Vec<SigmoCallsBytes> = recipients.iter().map(|r| SigmoCallsBytes::of(r)).collect();
        self.0.with(|cb, user_data| {
            if let Some(f) = cb.group.send_call_message_to_group {
                // SAFETY: buffers live during the call.
                unsafe {
                    f(user_data, SigmoCallsBytes::of(group_id), SigmoCallsBytes::of(message), urgency, list.as_ptr(), list.len())
                };
            }
        });
    }
}

/// # Safety
/// `members` points to `count` members whose bytes are readable, unless `count` is 0.
unsafe fn members_arg(members: *const SigmoCallsGroupMember, count: usize) -> Option<Vec<GroupMember>> {
    if members.is_null() && count > 0 {
        return None;
    }
    let list = if count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(members, count) } };
    Some(
        list.iter()
            .map(|m| GroupMember { user_id: unsafe { m.user_id.to_vec() }, member_id: unsafe { m.member_id.to_vec() } })
            .collect(),
    )
}

/// Runs `f` with the engine's group call `client`; an unknown client is `ERR_NO_CALL`.
fn with_client(
    engine: *mut SigmoCallsEngine,
    client: u32,
    f: impl FnOnce(&mut ringrtc::core::call_manager::CallManager<ringrtc::native::NativePlatform>) -> i32,
) -> i32 {
    with_engine(engine, |e| {
        if !e.shared.has_group_client(client) {
            return ERR_NO_CALL;
        }
        f(&mut e.shared.call_manager())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_http_response(
    engine: *mut SigmoCallsEngine,
    request_id: u32,
    status: u16,
    body: SigmoCallsBytes,
) -> i32 {
    with_engine(engine, |e| {
        let response = (status != 0).then(|| http::Response { status: status.into(), body: unsafe { body.to_vec() } });
        e.shared.call_manager().received_http_response(request_id, response);
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_group_peek(
    engine: *mut SigmoCallsEngine,
    request_id: u32,
    sfu_url: *const c_char,
    membership_proof: SigmoCallsBytes,
    members: *const SigmoCallsGroupMember,
    member_count: usize,
) -> i32 {
    with_engine(engine, |e| {
        let (Some(url), Some(members)) = (unsafe { str_arg(sfu_url) }, unsafe { members_arg(members, member_count) })
        else {
            return ERR_INVALID_ARGUMENT;
        };
        let proof = unsafe { membership_proof.to_vec() };
        e.shared.call_manager().peek_group_call(request_id, url.to_string(), proof, members);
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_group_create(
    engine: *mut SigmoCallsEngine,
    group_id: SigmoCallsBytes,
    sfu_url: *const c_char,
    audio_levels_interval_ms: u32,
    client_out: *mut u32,
) -> i32 {
    with_engine(engine, |e| {
        let Some(url) = (unsafe { str_arg(sfu_url) }) else { return ERR_INVALID_ARGUMENT };
        let group_id = unsafe { group_id.to_vec() };
        if group_id.is_empty() || client_out.is_null() {
            return ERR_INVALID_ARGUMENT;
        }
        let shared = &e.shared;
        shared.outgoing_video_source.adapt_output_format(GROUP_MAX_VIDEO_WIDTH, GROUP_MAX_VIDEO_HEIGHT, MAX_VIDEO_FPS);
        let interval = (audio_levels_interval_ms > 0)
            .then(|| Duration::from_millis(audio_levels_interval_ms.max(AUDIO_LEVELS_TICK_MS).into()));
        let sink: Option<Box<dyn VideoSink>> = if shared.main { Some(Box::new(MainVideoSink)) } else { None };
        let result = shared.call_manager().create_group_call_client(CreateGroupCallParams {
            group_id,
            sfu_url: url.to_string(),
            hkdf_extra_info: Vec::new(),
            audio_levels_interval: interval,
            dred_duration: 0,
            svc_config: None,
            outgoing_audio_track: shared.outgoing_audio_track.clone(),
            outgoing_video_track: shared.outgoing_video_track.clone(),
            incoming_video_sink: sink,
        });
        match result {
            Ok(client) => {
                shared.add_group_client(client);
                // A new group call starts with the microphone and camera as set (RingRTC's default is unmuted).
                let mut cm = shared.call_manager();
                cm.set_outgoing_audio_muted(client, !shared.audio_on());
                cm.set_outgoing_video_muted(client, !shared.video_on());
                info!("group call client {client} created");
                // SAFETY: checked for null.
                unsafe { *client_out = client };
                OK
            }
            Err(err) => {
                warn!("cannot create a group call: {err}");
                ERR_FAILED
            }
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_group_connect(engine: *mut SigmoCallsEngine, client: u32) -> i32 {
    with_client(engine, client, |cm| {
        cm.connect(client);
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_group_join(engine: *mut SigmoCallsEngine, client: u32) -> i32 {
    with_client(engine, client, |cm| {
        cm.join(client);
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_group_disconnect(engine: *mut SigmoCallsEngine, client: u32) -> i32 {
    with_client(engine, client, |cm| {
        cm.disconnect(client);
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_group_delete(engine: *mut SigmoCallsEngine, client: u32) -> i32 {
    with_engine(engine, |e| {
        if !e.shared.remove_group_client(client) {
            return ERR_NO_CALL;
        }
        e.shared.call_manager().delete_group_call_client(client);
        e.shared.outgoing_video_source.adapt_output_format(MAX_VIDEO_WIDTH, MAX_VIDEO_HEIGHT, MAX_VIDEO_FPS);
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_group_ring(engine: *mut SigmoCallsEngine, client: u32) -> i32 {
    with_client(engine, client, |cm| {
        cm.group_ring(client, None);
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_group_set_membership_proof(
    engine: *mut SigmoCallsEngine,
    client: u32,
    proof: SigmoCallsBytes,
) -> i32 {
    with_client(engine, client, |cm| {
        cm.set_membership_proof(client, unsafe { proof.to_vec() });
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_group_set_members(
    engine: *mut SigmoCallsEngine,
    client: u32,
    members: *const SigmoCallsGroupMember,
    count: usize,
) -> i32 {
    let Some(members) = (unsafe { members_arg(members, count) }) else { return ERR_INVALID_ARGUMENT };
    with_client(engine, client, |cm| {
        cm.set_group_members(client, members);
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_group_request_video(
    engine: *mut SigmoCallsEngine,
    client: u32,
    requests: *const SigmoCallsVideoRequest,
    count: usize,
    active_speaker_height: u16,
) -> i32 {
    if requests.is_null() && count > 0 {
        return ERR_INVALID_ARGUMENT;
    }
    let list = if count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(requests, count) } };
    let requests: Vec<VideoRequest> = list
        .iter()
        .map(|r| VideoRequest { demux_id: r.demux_id, width: r.width, height: r.height, framerate: None })
        .collect();
    with_client(engine, client, |cm| {
        cm.request_video(client, requests, active_speaker_height);
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_cancel_group_ring(
    engine: *mut SigmoCallsEngine,
    group_id: SigmoCallsBytes,
    ring_id: i64,
    reason: i32,
) -> i32 {
    with_engine(engine, |e| {
        let reason = match reason {
            -1 => None,
            0 => Some(RingCancelReason::DeclinedByUser),
            1 => Some(RingCancelReason::Busy),
            _ => return ERR_INVALID_ARGUMENT,
        };
        match e.shared.call_manager().cancel_group_ring(unsafe { group_id.to_vec() }, ring_id.into(), reason) {
            Ok(()) => OK,
            Err(err) => {
                warn!("cannot cancel a group ring: {err}");
                ERR_FAILED
            }
        }
    })
}

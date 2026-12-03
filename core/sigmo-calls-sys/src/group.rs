// SPDX-License-Identifier: AGPL-3.0-or-later
//! Group calls of `libsigmo_calls.so` (section "Group calls" of `sigmo_calls.h`): types, the callbacks as
//! [`GroupEvent`]s and the [`Engine`] methods.

use std::ffi::{c_char, c_void};

use super::{check, cstring, deliver, ffi::Bytes, lossy, Engine, Event, Result};

/// HTTP method of a request of the SFU client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Put,
    Post,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    NotConnected,
    Connecting,
    Connected,
    Reconnecting,
}

/// Join state; `Pending` and `Joined` with this device's demux id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinState {
    NotJoined,
    Joining,
    Pending(u32),
    Joined(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupEndReason {
    Left,
    ServerEnded,
    Denied,
    Removed,
    Busy,
    Full,
    ConnectionFailed,
    JoinFailed,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingUpdate {
    Requested,
    Expired,
    AcceptedElsewhere,
    DeclinedElsewhere,
    BusyLocally,
    BusyElsewhere,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingCancelReason {
    Declined,
    Busy,
}

/// An HTTP request of the SFU client; answer with [`Engine::http_response`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

/// A member of a group: ACI (16 bytes) and the ACI encrypted with the group's secret parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupMember {
    pub user_id: Vec<u8>,
    pub member_id: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeekInfo {
    /// Demux id and ACI (empty when unknown) of each device in the call.
    pub devices: Vec<(u32, Vec<u8>)>,
    pub pending_count: usize,
    /// Empty when unknown.
    pub creator: Vec<u8>,
    /// None: no call.
    pub era_id: Option<String>,
    /// 0 = unknown.
    pub max_devices: u32,
}

/// Another device in a joined group call. `None`: not known yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDevice {
    pub demux_id: u32,
    pub user_id: Vec<u8>,
    pub media_keys_received: bool,
    pub audio_muted: Option<bool>,
    pub video_muted: Option<bool>,
    pub presenting: Option<bool>,
    pub sharing_screen: Option<bool>,
    pub added_time_ms: u64,
    pub speaker_time_ms: u64,
}

/// The size in which a device is shown (0 x 0: not shown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoRequest {
    pub demux_id: u32,
    pub width: u16,
    pub height: u16,
}

/// What an engine reports about group calls (`client`: the id of [`Engine::group_create`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupEvent {
    /// Send an opaque call message to the group's members, or only to `recipients` (ACIs) when not empty.
    SendToGroup { group_id: Vec<u8>, message: Vec<u8>, urgent: bool, recipients: Vec<Vec<u8>> },
    Http { request_id: u32, request: HttpRequest },
    RequestMembershipProof { client: u32 },
    RequestMembers { client: u32 },
    Connection { client: u32, state: ConnectionState },
    Join { client: u32, state: JoinState },
    RemoteDevices { client: u32, devices: Vec<RemoteDevice> },
    PeekChanged { client: u32, peek: PeekInfo },
    /// Answer of [`Engine::group_peek`]: the peek, or the HTTP status of the failure.
    PeekResult { request_id: u32, result: std::result::Result<PeekInfo, u16> },
    Ended { client: u32, reason: GroupEndReason },
    Ring { group_id: Vec<u8>, ring_id: i64, sender: Vec<u8>, update: RingUpdate },
    AudioLevels { client: u32, captured: u16, levels: Vec<(u32, u16)> },
}

pub(crate) mod ffi {
    use std::ffi::{c_char, c_void};

    use super::super::ffi::Bytes;

    #[repr(C)]
    pub struct HttpHeader {
        pub name: *const c_char,
        pub value: *const c_char,
    }

    #[repr(C)]
    pub struct HttpRequest {
        pub method: i32,
        pub url: *const c_char,
        pub headers: *const HttpHeader,
        pub header_count: usize,
        pub has_body: bool,
        pub body: Bytes,
    }

    #[repr(C)]
    pub struct GroupMember {
        pub user_id: Bytes,
        pub member_id: Bytes,
    }

    #[repr(C)]
    pub struct PeekDevice {
        pub demux_id: u32,
        pub user_id: Bytes,
    }

    #[repr(C)]
    pub struct PeekInfo {
        pub devices: *const PeekDevice,
        pub device_count: usize,
        pub pending_count: usize,
        pub creator: Bytes,
        pub era_id: *const c_char,
        pub max_devices: u32,
    }

    #[repr(C)]
    pub struct RemoteDevice {
        pub demux_id: u32,
        pub user_id: Bytes,
        pub media_keys_received: bool,
        pub audio_muted: i8,
        pub video_muted: i8,
        pub presenting: i8,
        pub sharing_screen: i8,
        pub added_time_ms: u64,
        pub speaker_time_ms: u64,
    }

    #[repr(C)]
    pub struct AudioLevel {
        pub demux_id: u32,
        pub level: u16,
    }

    #[repr(C)]
    pub struct VideoRequest {
        pub demux_id: u32,
        pub width: u16,
        pub height: u16,
    }

    /// The group call callbacks at the end of `SigmoCallsCallbacks` (function pointers only: the same layout as
    /// the fields one after another).
    #[repr(C)]
    pub struct GroupCallbacks {
        pub send_call_message_to_group: Option<unsafe extern "C" fn(*mut c_void, Bytes, Bytes, i32, *const Bytes, usize)>,
        pub http_request: Option<unsafe extern "C" fn(*mut c_void, u32, *const HttpRequest)>,
        pub group_request_membership_proof: Option<unsafe extern "C" fn(*mut c_void, u32)>,
        pub group_request_members: Option<unsafe extern "C" fn(*mut c_void, u32)>,
        pub group_connection_state: Option<unsafe extern "C" fn(*mut c_void, u32, i32)>,
        pub group_join_state: Option<unsafe extern "C" fn(*mut c_void, u32, i32, u32)>,
        pub group_remote_devices: Option<unsafe extern "C" fn(*mut c_void, u32, *const RemoteDevice, usize)>,
        pub group_peek_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *const PeekInfo)>,
        pub peek_result: Option<unsafe extern "C" fn(*mut c_void, u32, u16, *const PeekInfo)>,
        pub group_ended: Option<unsafe extern "C" fn(*mut c_void, u32, i32)>,
        pub group_ring: Option<unsafe extern "C" fn(*mut c_void, Bytes, i64, Bytes, i32)>,
        pub group_audio_levels: Option<unsafe extern "C" fn(*mut c_void, u32, u16, *const AudioLevel, usize)>,
    }
}

/// # Safety
/// `ptr` points to `len` valid elements unless it is null or `len` is 0.
unsafe fn slice<'a, T>(ptr: *const T, len: usize) -> &'a [T] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

fn tri(v: i8) -> Option<bool> {
    match v {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// # Safety
/// A peek info of the library, valid during the call.
unsafe fn peek_info(p: &ffi::PeekInfo) -> PeekInfo {
    unsafe {
        PeekInfo {
            devices: slice(p.devices, p.device_count).iter().map(|d| (d.demux_id, d.user_id.to_vec())).collect(),
            pending_count: p.pending_count,
            creator: p.creator.to_vec(),
            era_id: (!p.era_id.is_null()).then(|| lossy(p.era_id)),
            max_devices: p.max_devices,
        }
    }
}

fn group(event: GroupEvent) -> Option<Event> {
    Some(Event::Group(event))
}

unsafe extern "C" fn on_send_to_group(ud: *mut c_void, group_id: Bytes, message: Bytes, urgency: i32, recipients: *const Bytes, count: usize) {
    unsafe {
        deliver(ud, || {
            group(GroupEvent::SendToGroup {
                group_id: group_id.to_vec(),
                message: message.to_vec(),
                urgent: urgency != 0,
                recipients: slice(recipients, count).iter().map(|r| r.to_vec()).collect(),
            })
        })
    }
}

unsafe extern "C" fn on_http_request(ud: *mut c_void, request_id: u32, request: *const ffi::HttpRequest) {
    unsafe {
        deliver(ud, || {
            let r = request.as_ref()?;
            let method = match r.method {
                0 => HttpMethod::Get,
                1 => HttpMethod::Put,
                2 => HttpMethod::Post,
                3 => HttpMethod::Delete,
                _ => return None,
            };
            let headers = slice(r.headers, r.header_count).iter().map(|h| (lossy(h.name), lossy(h.value))).collect();
            let request = HttpRequest { method, url: lossy(r.url), headers, body: r.has_body.then(|| r.body.to_vec()) };
            group(GroupEvent::Http { request_id, request })
        })
    }
}

unsafe extern "C" fn on_request_proof(ud: *mut c_void, client: u32) {
    unsafe { deliver(ud, || group(GroupEvent::RequestMembershipProof { client })) }
}

unsafe extern "C" fn on_request_members(ud: *mut c_void, client: u32) {
    unsafe { deliver(ud, || group(GroupEvent::RequestMembers { client })) }
}

unsafe extern "C" fn on_connection(ud: *mut c_void, client: u32, state: i32) {
    unsafe {
        deliver(ud, || {
            let state = match state {
                1 => ConnectionState::Connecting,
                2 => ConnectionState::Connected,
                3 => ConnectionState::Reconnecting,
                _ => ConnectionState::NotConnected,
            };
            group(GroupEvent::Connection { client, state })
        })
    }
}

unsafe extern "C" fn on_join(ud: *mut c_void, client: u32, state: i32, demux_id: u32) {
    unsafe {
        deliver(ud, || {
            let state = match state {
                1 => JoinState::Joining,
                2 => JoinState::Pending(demux_id),
                3 => JoinState::Joined(demux_id),
                _ => JoinState::NotJoined,
            };
            group(GroupEvent::Join { client, state })
        })
    }
}

unsafe extern "C" fn on_remote_devices(ud: *mut c_void, client: u32, devices: *const ffi::RemoteDevice, count: usize) {
    unsafe {
        deliver(ud, || {
            let devices = slice(devices, count)
                .iter()
                .map(|d| RemoteDevice {
                    demux_id: d.demux_id,
                    user_id: d.user_id.to_vec(),
                    media_keys_received: d.media_keys_received,
                    audio_muted: tri(d.audio_muted),
                    video_muted: tri(d.video_muted),
                    presenting: tri(d.presenting),
                    sharing_screen: tri(d.sharing_screen),
                    added_time_ms: d.added_time_ms,
                    speaker_time_ms: d.speaker_time_ms,
                })
                .collect();
            group(GroupEvent::RemoteDevices { client, devices })
        })
    }
}

unsafe extern "C" fn on_peek_changed(ud: *mut c_void, client: u32, peek: *const ffi::PeekInfo) {
    unsafe { deliver(ud, || group(GroupEvent::PeekChanged { client, peek: peek_info(peek.as_ref()?) })) }
}

unsafe extern "C" fn on_peek_result(ud: *mut c_void, request_id: u32, status: u16, peek: *const ffi::PeekInfo) {
    unsafe {
        deliver(ud, || {
            let result = match peek.as_ref() {
                Some(p) if status == 200 => Ok(peek_info(p)),
                _ => Err(status),
            };
            group(GroupEvent::PeekResult { request_id, result })
        })
    }
}

unsafe extern "C" fn on_ended(ud: *mut c_void, client: u32, reason: i32) {
    unsafe {
        deliver(ud, || {
            let reason = match reason {
                0 => GroupEndReason::Left,
                1 => GroupEndReason::ServerEnded,
                2 => GroupEndReason::Denied,
                3 => GroupEndReason::Removed,
                4 => GroupEndReason::Busy,
                5 => GroupEndReason::Full,
                6 => GroupEndReason::ConnectionFailed,
                7 => GroupEndReason::JoinFailed,
                _ => GroupEndReason::Other,
            };
            group(GroupEvent::Ended { client, reason })
        })
    }
}

unsafe extern "C" fn on_ring(ud: *mut c_void, group_id: Bytes, ring_id: i64, sender: Bytes, update: i32) {
    unsafe {
        deliver(ud, || {
            let update = match update {
                0 => RingUpdate::Requested,
                1 => RingUpdate::Expired,
                2 => RingUpdate::AcceptedElsewhere,
                3 => RingUpdate::DeclinedElsewhere,
                4 => RingUpdate::BusyLocally,
                5 => RingUpdate::BusyElsewhere,
                6 => RingUpdate::Cancelled,
                _ => return None,
            };
            group(GroupEvent::Ring { group_id: group_id.to_vec(), ring_id, sender: sender.to_vec(), update })
        })
    }
}

unsafe extern "C" fn on_levels(ud: *mut c_void, client: u32, captured: u16, levels: *const ffi::AudioLevel, count: usize) {
    unsafe {
        deliver(ud, || {
            let levels = slice(levels, count).iter().map(|l| (l.demux_id, l.level)).collect();
            group(GroupEvent::AudioLevels { client, captured, levels })
        })
    }
}

pub(crate) fn callbacks() -> ffi::GroupCallbacks {
    ffi::GroupCallbacks {
        send_call_message_to_group: Some(on_send_to_group),
        http_request: Some(on_http_request),
        group_request_membership_proof: Some(on_request_proof),
        group_request_members: Some(on_request_members),
        group_connection_state: Some(on_connection),
        group_join_state: Some(on_join),
        group_remote_devices: Some(on_remote_devices),
        group_peek_changed: Some(on_peek_changed),
        peek_result: Some(on_peek_result),
        group_ended: Some(on_ended),
        group_ring: Some(on_ring),
        group_audio_levels: Some(on_levels),
    }
}

/// The functions of group calls in the loaded library.
pub(crate) struct GroupApi {
    pub http_response: unsafe extern "C" fn(*mut super::ffi::Engine, u32, u16, Bytes) -> i32,
    pub peek: unsafe extern "C" fn(*mut super::ffi::Engine, u32, *const c_char, Bytes, *const ffi::GroupMember, usize) -> i32,
    pub create: unsafe extern "C" fn(*mut super::ffi::Engine, Bytes, *const c_char, u32, *mut u32) -> i32,
    pub connect: unsafe extern "C" fn(*mut super::ffi::Engine, u32) -> i32,
    pub join: unsafe extern "C" fn(*mut super::ffi::Engine, u32) -> i32,
    pub disconnect: unsafe extern "C" fn(*mut super::ffi::Engine, u32) -> i32,
    pub delete: unsafe extern "C" fn(*mut super::ffi::Engine, u32) -> i32,
    pub ring: unsafe extern "C" fn(*mut super::ffi::Engine, u32) -> i32,
    pub set_membership_proof: unsafe extern "C" fn(*mut super::ffi::Engine, u32, Bytes) -> i32,
    pub set_members: unsafe extern "C" fn(*mut super::ffi::Engine, u32, *const ffi::GroupMember, usize) -> i32,
    pub request_video: unsafe extern "C" fn(*mut super::ffi::Engine, u32, *const ffi::VideoRequest, usize, u16) -> i32,
    pub cancel_ring: unsafe extern "C" fn(*mut super::ffi::Engine, Bytes, i64, i32) -> i32,
}

fn members_to_c(members: &[GroupMember]) -> Vec<ffi::GroupMember> {
    members.iter().map(|m| ffi::GroupMember { user_id: Bytes::of(&m.user_id), member_id: Bytes::of(&m.member_id) }).collect()
}

impl Engine {
    /// The answer to [`GroupEvent::Http`]: status and body, or None when the request failed.
    pub fn http_response(&self, request_id: u32, response: Option<(u16, &[u8])>) -> Result<()> {
        let (status, body) = response.unwrap_or((0, &[]));
        check(unsafe { (self.api.group.http_response)(self.raw, request_id, status, Bytes::of(body)) })
    }

    /// Asks the SFU who is in the call of the group whose `membership_proof` is given ([`GroupEvent::PeekResult`]).
    pub fn group_peek(&self, request_id: u32, sfu_url: &str, membership_proof: &[u8], members: &[GroupMember]) -> Result<()> {
        let url = cstring(sfu_url)?;
        let list = members_to_c(members);
        check(unsafe {
            (self.api.group.peek)(self.raw, request_id, url.as_ptr(), Bytes::of(membership_proof), list.as_ptr(), list.len())
        })
    }

    /// Creates the client of the call of `group_id`; audio levels every `audio_levels_ms` (0 = none).
    pub fn group_create(&self, group_id: &[u8], sfu_url: &str, audio_levels_ms: u32) -> Result<u32> {
        let url = cstring(sfu_url)?;
        let mut client = 0;
        check(unsafe { (self.api.group.create)(self.raw, Bytes::of(group_id), url.as_ptr(), audio_levels_ms, &mut client) })?;
        Ok(client)
    }

    pub fn group_connect(&self, client: u32) -> Result<()> {
        check(unsafe { (self.api.group.connect)(self.raw, client) })
    }

    pub fn group_join(&self, client: u32) -> Result<()> {
        check(unsafe { (self.api.group.join)(self.raw, client) })
    }

    /// Leaves the call; [`GroupEvent::Ended`] follows.
    pub fn group_disconnect(&self, client: u32) -> Result<()> {
        check(unsafe { (self.api.group.disconnect)(self.raw, client) })
    }

    pub fn group_delete(&self, client: u32) -> Result<()> {
        check(unsafe { (self.api.group.delete)(self.raw, client) })
    }

    pub fn group_ring(&self, client: u32) -> Result<()> {
        check(unsafe { (self.api.group.ring)(self.raw, client) })
    }

    pub fn group_set_membership_proof(&self, client: u32, proof: &[u8]) -> Result<()> {
        check(unsafe { (self.api.group.set_membership_proof)(self.raw, client, Bytes::of(proof)) })
    }

    pub fn group_set_members(&self, client: u32, members: &[GroupMember]) -> Result<()> {
        let list = members_to_c(members);
        check(unsafe { (self.api.group.set_members)(self.raw, client, list.as_ptr(), list.len()) })
    }

    pub fn group_request_video(&self, client: u32, requests: &[VideoRequest], active_speaker_height: u16) -> Result<()> {
        let list: Vec<ffi::VideoRequest> = requests
            .iter()
            .map(|r| ffi::VideoRequest { demux_id: r.demux_id, width: r.width, height: r.height })
            .collect();
        check(unsafe { (self.api.group.request_video)(self.raw, client, list.as_ptr(), list.len(), active_speaker_height) })
    }

    /// Ends a ring here; `reason` None: silently, else our other devices learn it.
    pub fn cancel_group_ring(&self, group_id: &[u8], ring_id: i64, reason: Option<RingCancelReason>) -> Result<()> {
        let reason = match reason {
            None => -1,
            Some(RingCancelReason::Declined) => 0,
            Some(RingCancelReason::Busy) => 1,
        };
        check(unsafe { (self.api.group.cancel_ring)(self.raw, Bytes::of(group_id), ring_id, reason) })
    }
}

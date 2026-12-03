// SPDX-License-Identifier: AGPL-3.0-or-later
//! Safe interface to `libsigmo_calls.so`, the calling library (RingRTC with Signal's WebRTC) behind
//! `core/sigmo-calls/include/sigmo_calls.h`. Read the notes there on threads, signaling and identity keys.
//!
//! The library is opened on first use with `dlopen` (`RTLD_NOW | RTLD_LOCAL`): from `$SIGMO_CALLS_LIBRARY` if set,
//! else as `libsigmo_calls.so` through the usual search (RUNPATH of the program, `LD_LIBRARY_PATH`). The program
//! itself must not export OpenSSL symbol names (BoringSSL of libsignal): the library binds `SSL_*`/`EVP_*` to
//! the system OpenSSL. Programs that link the library at build time (the C++ side for video) need
//! `-Wl,--exclude-libs,ALL`, which `core/CMakeLists.txt` adds to the target `sigmo_core`.
//!
//! Event handlers run on RingRTC's threads: copy, hand over (e.g. into a channel) and return. Never block in them
//! and never call back into an [`Engine`] from inside one. A panic in a handler is caught and logged to stderr.

use std::ffi::{c_char, c_void, CStr, CString};
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

mod group;
pub use group::{
    ConnectionState, GroupEndReason, GroupEvent, GroupMember, HttpMethod, HttpRequest, JoinState, PeekInfo,
    RemoteDevice, RingCancelReason, RingUpdate, VideoRequest,
};

/// Version of the C interface this crate is written against (`SIGMO_CALLS_API_VERSION`).
pub const API_VERSION: u32 = 4;

/// RingRTC's 64-bit call id (CallMessage `id`).
pub type CallId = u64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The library could not be loaded or has another interface version.
    Unavailable(String),
    InvalidArgument,
    /// No active call, or not the one named.
    NoCall,
    Unimplemented,
    /// The library failed; details are in its log.
    Failed,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unavailable(why) => write!(f, "calls unavailable: {why}"),
            Error::InvalidArgument => f.write_str("invalid argument"),
            Error::NoCall => f.write_str("no such call"),
            Error::Unimplemented => f.write_str("not implemented"),
            Error::Failed => f.write_str("calling library failed"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    Audio,
    Video,
}

/// Hangup types, numbered as CallMessage.Hangup.Type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HangupType {
    Normal,
    /// Accepted on another device of the callee.
    Accepted,
    /// Declined on another device of the callee.
    Declined,
    /// Busy on another device of the callee.
    Busy,
    NeedPermission,
}

impl HangupType {
    /// The protobuf number.
    pub fn to_proto(self) -> i32 {
        match self {
            HangupType::Normal => 0,
            HangupType::Accepted => 1,
            HangupType::Declined => 2,
            HangupType::Busy => 3,
            HangupType::NeedPermission => 4,
        }
    }

    /// From the protobuf number; unknown numbers are a normal hangup (as RingRTC does).
    pub fn from_proto(value: i32) -> Self {
        match value {
            1 => HangupType::Accepted,
            2 => HangupType::Declined,
            3 => HangupType::Busy,
            4 => HangupType::NeedPermission,
            _ => HangupType::Normal,
        }
    }
}

/// A signaling message to send (fields of CallMessage).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    Offer { media: Media, opaque: Vec<u8> },
    Answer { opaque: Vec<u8> },
    Ice { candidates: Vec<Vec<u8>> },
    Hangup { kind: HangupType, device_id: Option<u32> },
    Busy,
}

impl Signal {
    /// Offers and hangups are sent urgently, the rest not (as Signal Desktop).
    pub fn urgent(&self) -> bool {
        matches!(self, Signal::Offer { .. } | Signal::Hangup { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    LocalHangup,
    /// Before connecting this means the callee declined.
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    GlareFailure,
    /// Too old when it arrived: a missed call.
    OfferExpired,
    /// Another call was active; RingRTC sent busy.
    WhileActive,
    OfferWithGlare,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallState {
    /// Proceed or drop.
    Incoming(Media),
    /// Proceed.
    Outgoing(Media),
    Ringing,
    Connected,
    Reconnecting,
    Ended(EndReason),
    Rejected(RejectReason),
    /// Nothing more comes for this call id.
    Concluded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteMedia {
    Audio,
    Video,
    Screen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adapter {
    Unknown,
    Ethernet,
    Wifi,
    Cellular,
    Vpn,
    Loopback,
}

/// What an engine reports, from RingRTC's threads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Send `signal` to `peer` (device `device_id`, `None` = all devices), then call
    /// [`Engine::message_sent`] or [`Engine::message_send_failed`].
    Send {
        peer: String,
        call_id: CallId,
        device_id: Option<u32>,
        signal: Signal,
    },
    /// Send an opaque call message to one account (group calls); `urgent` = handle immediately.
    SendCallMessage {
        recipient_uuid: Vec<u8>,
        message: Vec<u8>,
        urgent: bool,
    },
    State {
        peer: String,
        call_id: CallId,
        state: CallState,
    },
    RemoteMedia {
        peer: String,
        kind: RemoteMedia,
        enabled: bool,
    },
    NetworkRoute {
        peer: String,
        adapter: Adapter,
        local_relayed: bool,
        remote_relayed: bool,
    },
    /// Levels 0 to 32767 of the microphone and of the received audio.
    AudioLevels {
        peer: String,
        captured: u16,
        received: u16,
    },
    LowBandwidthForVideo {
        peer: String,
        recovered: bool,
    },
    Group(GroupEvent),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audio {
    /// PulseAudio API (PipeWire), default devices, streams with media.role "phone".
    Devices,
    /// No audio device: the microphone is a sine tone (`hz`, 0 = silence), received audio is discarded.
    Tone { hz: u32 },
}

/// What an engine sends while its video is enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Camera {
    /// Frames of the C++ side (`sigmo_calls_video_send_frame`, main engine only); other engines send nothing.
    #[default]
    Frames,
    /// A moving test picture made by the library (tests, demo counterpart).
    Pattern,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineConfig {
    pub audio: Audio,
    pub camera: Camera,
    /// The process's main engine, which the video functions of the C++ side use.
    pub main: bool,
    /// WebRTC field trials, empty for none.
    pub field_trials: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IceServer {
    pub username: String,
    pub password: String,
    /// Host name for TLS when the urls contain IP addresses, may be empty.
    pub hostname: String,
    pub urls: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataMode {
    Low,
    Normal,
}

/// A received offer (CallMessage.offer) with what RingRTC needs around it.
#[derive(Debug, Clone, Copy)]
pub struct ReceivedOffer<'a> {
    pub peer: &'a str,
    pub sender_device_id: u32,
    pub local_device_id: u32,
    /// Time since the message was sent (envelope timestamp).
    pub age: Duration,
    pub call_id: CallId,
    pub media: Media,
    pub opaque: &'a [u8],
    /// Public identity keys without the key type byte.
    pub sender_identity_key: &'a [u8],
    pub local_identity_key: &'a [u8],
}

/// A received answer (CallMessage.answer).
#[derive(Debug, Clone, Copy)]
pub struct ReceivedAnswer<'a> {
    pub peer: &'a str,
    pub sender_device_id: u32,
    pub call_id: CallId,
    pub opaque: &'a [u8],
    pub sender_identity_key: &'a [u8],
    pub local_identity_key: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
    Trace = 5,
}

mod ffi {
    use std::ffi::{c_char, c_void};

    pub const OK: i32 = 0;
    pub const ERR_INVALID_ARGUMENT: i32 = 1;
    pub const ERR_NO_CALL: i32 = 2;
    pub const ERR_UNIMPLEMENTED: i32 = 3;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Bytes {
        pub data: *const u8,
        pub len: usize,
    }

    impl Bytes {
        pub fn of(b: &[u8]) -> Self {
            Bytes {
                data: b.as_ptr(),
                len: b.len(),
            }
        }

        /// # Safety
        /// `data` must point to `len` readable bytes unless `len` is 0.
        pub unsafe fn to_vec(self) -> Vec<u8> {
            if self.len == 0 || self.data.is_null() {
                Vec::new()
            } else {
                unsafe { std::slice::from_raw_parts(self.data, self.len) }.to_vec()
            }
        }
    }

    #[repr(C)]
    pub struct Signal {
        pub kind: i32,
        pub peer_id: *const c_char,
        pub call_id: u64,
        pub device_id: u32,
        pub media_type: i32,
        pub opaque: Bytes,
        pub candidates: *const Bytes,
        pub candidate_count: usize,
        pub hangup_type: i32,
        pub hangup_device_id: u32,
    }

    #[repr(C)]
    pub struct Callbacks {
        pub send_signal: Option<unsafe extern "C" fn(*mut c_void, *const Signal)>,
        pub send_call_message: Option<unsafe extern "C" fn(*mut c_void, Bytes, Bytes, i32)>,
        pub call_state: Option<unsafe extern "C" fn(*mut c_void, *const c_char, u64, i32, i32)>,
        pub remote_media: Option<unsafe extern "C" fn(*mut c_void, *const c_char, i32, bool)>,
        pub network_route: Option<unsafe extern "C" fn(*mut c_void, *const c_char, i32, bool, bool)>,
        pub audio_levels: Option<unsafe extern "C" fn(*mut c_void, *const c_char, u16, u16)>,
        pub low_bandwidth_for_video: Option<unsafe extern "C" fn(*mut c_void, *const c_char, bool)>,
        pub group: super::group::ffi::GroupCallbacks,
    }

    #[repr(C)]
    pub struct EngineConfig {
        pub audio: i32,
        pub tone_hz: u32,
        pub camera: i32,
        pub main: bool,
        pub field_trials: *const c_char,
    }

    #[repr(C)]
    pub struct IceServer {
        pub username: *const c_char,
        pub password: *const c_char,
        pub hostname: *const c_char,
        pub urls: *const *const c_char,
        pub url_count: usize,
    }

    pub enum Engine {}

    pub type LogFn = unsafe extern "C" fn(*mut c_void, i32, *const c_char, *const c_char);
}

/// The functions of the loaded library.
struct Api {
    set_logger: unsafe extern "C" fn(Option<ffi::LogFn>, *mut c_void, i32),
    engine_new: unsafe extern "C" fn(
        *const ffi::EngineConfig,
        *const ffi::Callbacks,
        *mut c_void,
        *mut *mut ffi::Engine,
    ) -> i32,
    engine_free: unsafe extern "C" fn(*mut ffi::Engine),
    set_self_uuid: unsafe extern "C" fn(*mut ffi::Engine, ffi::Bytes) -> i32,
    set_ice_servers: unsafe extern "C" fn(*mut ffi::Engine, *const ffi::IceServer, usize) -> i32,
    start: unsafe extern "C" fn(*mut ffi::Engine, *const c_char, i32, u32, *mut u64) -> i32,
    proceed: unsafe extern "C" fn(*mut ffi::Engine, u64, bool, i32, u32) -> i32,
    accept: unsafe extern "C" fn(*mut ffi::Engine, u64) -> i32,
    drop_call: unsafe extern "C" fn(*mut ffi::Engine, u64) -> i32,
    hangup: unsafe extern "C" fn(*mut ffi::Engine) -> i32,
    message_sent: unsafe extern "C" fn(*mut ffi::Engine, u64) -> i32,
    message_send_failed: unsafe extern "C" fn(*mut ffi::Engine, u64) -> i32,
    received_offer: unsafe extern "C" fn(
        *mut ffi::Engine,
        *const c_char,
        u32,
        u32,
        u64,
        u64,
        i32,
        ffi::Bytes,
        ffi::Bytes,
        ffi::Bytes,
    ) -> i32,
    received_answer:
        unsafe extern "C" fn(*mut ffi::Engine, *const c_char, u32, u64, ffi::Bytes, ffi::Bytes, ffi::Bytes) -> i32,
    received_ice: unsafe extern "C" fn(*mut ffi::Engine, *const c_char, u32, u64, *const ffi::Bytes, usize) -> i32,
    received_hangup: unsafe extern "C" fn(*mut ffi::Engine, *const c_char, u32, u64, i32, u32) -> i32,
    received_busy: unsafe extern "C" fn(*mut ffi::Engine, *const c_char, u32, u64) -> i32,
    received_call_message: unsafe extern "C" fn(*mut ffi::Engine, ffi::Bytes, u32, u32, ffi::Bytes, u64) -> i32,
    set_audio_enabled: unsafe extern "C" fn(*mut ffi::Engine, bool) -> i32,
    set_video_enabled: unsafe extern "C" fn(*mut ffi::Engine, bool) -> i32,
    set_data_mode: unsafe extern "C" fn(*mut ffi::Engine, i32) -> i32,
    video_test_remote: unsafe extern "C" fn(*mut ffi::Engine, u32, u32, u32) -> i32,
    video_set_remote_sink: unsafe extern "C" fn(Option<RemoteVideoFn>, *mut c_void),
    group: group::GroupApi,
    _lib: libloading::Library,
}

fn load() -> std::result::Result<Api, String> {
    use libloading::os::unix::{Library, RTLD_LOCAL, RTLD_NOW};
    let name = std::env::var_os("SIGMO_CALLS_LIBRARY").unwrap_or_else(|| "libsigmo_calls.so".into());
    // SAFETY: loading runs no initialization code of ours beyond Rust's own (none with side effects).
    let lib: libloading::Library = unsafe { Library::open(Some(&name), RTLD_NOW | RTLD_LOCAL) }
        .map_err(|e| e.to_string())?
        .into();
    macro_rules! sym {
        ($name:literal) => {
            // SAFETY: the symbol has the type declared in `Api` (sigmo_calls.h).
            *unsafe { lib.get(concat!($name, "\0").as_bytes()) }.map_err(|e| e.to_string())?
        };
    }
    let version: unsafe extern "C" fn() -> u32 = sym!("sigmo_calls_api_version");
    // SAFETY: no arguments, no preconditions.
    let version = unsafe { version() };
    if version != API_VERSION {
        return Err(format!(
            "library has interface version {version}, expected {API_VERSION}"
        ));
    }
    Ok(Api {
        set_logger: sym!("sigmo_calls_set_logger"),
        engine_new: sym!("sigmo_calls_engine_new"),
        engine_free: sym!("sigmo_calls_engine_free"),
        set_self_uuid: sym!("sigmo_calls_set_self_uuid"),
        set_ice_servers: sym!("sigmo_calls_set_ice_servers"),
        start: sym!("sigmo_calls_start"),
        proceed: sym!("sigmo_calls_proceed"),
        accept: sym!("sigmo_calls_accept"),
        drop_call: sym!("sigmo_calls_drop"),
        hangup: sym!("sigmo_calls_hangup"),
        message_sent: sym!("sigmo_calls_message_sent"),
        message_send_failed: sym!("sigmo_calls_message_send_failed"),
        received_offer: sym!("sigmo_calls_received_offer"),
        received_answer: sym!("sigmo_calls_received_answer"),
        received_ice: sym!("sigmo_calls_received_ice"),
        received_hangup: sym!("sigmo_calls_received_hangup"),
        received_busy: sym!("sigmo_calls_received_busy"),
        received_call_message: sym!("sigmo_calls_received_call_message"),
        set_audio_enabled: sym!("sigmo_calls_set_audio_enabled"),
        set_video_enabled: sym!("sigmo_calls_set_video_enabled"),
        set_data_mode: sym!("sigmo_calls_set_data_mode"),
        video_test_remote: sym!("sigmo_calls_video_test_remote"),
        video_set_remote_sink: sym!("sigmo_calls_video_set_remote_sink"),
        group: group::GroupApi {
            http_response: sym!("sigmo_calls_http_response"),
            peek: sym!("sigmo_calls_group_peek"),
            create: sym!("sigmo_calls_group_create"),
            connect: sym!("sigmo_calls_group_connect"),
            join: sym!("sigmo_calls_group_join"),
            disconnect: sym!("sigmo_calls_group_disconnect"),
            delete: sym!("sigmo_calls_group_delete"),
            ring: sym!("sigmo_calls_group_ring"),
            set_membership_proof: sym!("sigmo_calls_group_set_membership_proof"),
            set_members: sym!("sigmo_calls_group_set_members"),
            request_video: sym!("sigmo_calls_group_request_video"),
            cancel_ring: sym!("sigmo_calls_cancel_group_ring"),
        },
        _lib: lib,
    })
}

fn api() -> Result<&'static Api> {
    static API: OnceLock<std::result::Result<Api, String>> = OnceLock::new();
    API.get_or_init(load)
        .as_ref()
        .map_err(|e| Error::Unavailable(e.clone()))
}

/// Whether the calling library can be used in this process (loads it on first call).
pub fn available() -> Result<()> {
    api().map(|_| ())
}

fn check(code: i32) -> Result<()> {
    match code {
        ffi::OK => Ok(()),
        ffi::ERR_INVALID_ARGUMENT => Err(Error::InvalidArgument),
        ffi::ERR_NO_CALL => Err(Error::NoCall),
        ffi::ERR_UNIMPLEMENTED => Err(Error::Unimplemented),
        _ => Err(Error::Failed),
    }
}

fn cstring(s: &str) -> Result<CString> {
    CString::new(s).map_err(|_| Error::InvalidArgument)
}

fn media_to_c(media: Media) -> i32 {
    match media {
        Media::Audio => 0,
        Media::Video => 1,
    }
}

fn media_from_c(value: i32) -> Media {
    if value == 1 {
        Media::Video
    } else {
        Media::Audio
    }
}

type LogHandler = Arc<dyn Fn(LogLevel, &str, &str) + Send + Sync>;
static LOGGER: RwLock<Option<LogHandler>> = RwLock::new(None);

unsafe extern "C" fn log_trampoline(_: *mut c_void, level: i32, target: *const c_char, message: *const c_char) {
    let handler = match LOGGER.read() {
        Ok(guard) => guard.clone(),
        Err(_) => return,
    };
    let Some(handler) = handler else { return };
    let level = match level {
        1 => LogLevel::Error,
        2 => LogLevel::Warn,
        3 => LogLevel::Info,
        4 => LogLevel::Debug,
        _ => LogLevel::Trace,
    };
    // SAFETY: the library passes valid NUL-terminated strings for the duration of the call.
    let (target, message) = unsafe { (lossy(target), lossy(message)) };
    if catch_unwind(AssertUnwindSafe(|| handler(level, &target, &message))).is_err() {
        eprintln!("sigmo-calls-sys: the log handler panicked");
    }
}

/// Log lines of RingRTC and WebRTC go to `handler` (from any thread, same rules as event handlers), up to `max`.
pub fn set_logger(handler: impl Fn(LogLevel, &str, &str) + Send + Sync + 'static, max: LogLevel) -> Result<()> {
    let api = api()?;
    if let Ok(mut guard) = LOGGER.write() {
        *guard = Some(Arc::new(handler));
    }
    // SAFETY: the trampoline matches the declared type and uses no user data.
    unsafe { (api.set_logger)(Some(log_trampoline), std::ptr::null_mut(), max as i32) };
    Ok(())
}

type RemoteVideoFn = unsafe extern "C" fn(*mut c_void, u32, u32, u32, *const u8, usize);
/// A received video frame: demux id of the sending device, width, height, packed I420.
type VideoHandler = Arc<dyn Fn(u32, u32, u32, &[u8]) + Send + Sync>;
static VIDEO_SINK: RwLock<Option<VideoHandler>> = RwLock::new(None);

unsafe extern "C" fn video_trampoline(_: *mut c_void, demux_id: u32, width: u32, height: u32, i420: *const u8, len: usize) {
    let handler = match VIDEO_SINK.read() {
        Ok(guard) => guard.clone(),
        Err(_) => return,
    };
    let Some(handler) = handler else { return };
    // SAFETY: the library passes `len` bytes for the duration of the call.
    let frame = unsafe { std::slice::from_raw_parts(i420, len) };
    if catch_unwind(AssertUnwindSafe(|| handler(demux_id, width, height, frame))).is_err() {
        eprintln!("sigmo-calls-sys: the video handler panicked");
    }
}

/// Video received by the main engine goes to `handler` (from decoder threads; for tools and tests, the application
/// takes it in C++), None turns it off.
pub fn set_remote_video_sink(handler: Option<Box<dyn Fn(u32, u32, u32, &[u8]) + Send + Sync>>) -> Result<()> {
    let api = api()?;
    let on = handler.is_some();
    if let Ok(mut guard) = VIDEO_SINK.write() {
        *guard = handler.map(Arc::from);
    }
    // SAFETY: the trampoline matches the declared type and uses no user data.
    unsafe { (api.video_set_remote_sink)(on.then_some(video_trampoline as RemoteVideoFn), std::ptr::null_mut()) };
    Ok(())
}

/// Turns the log of the library off.
pub fn clear_logger() {
    if let Ok(api) = api() {
        // SAFETY: no callback.
        unsafe { (api.set_logger)(None, std::ptr::null_mut(), 0) };
    }
    if let Ok(mut guard) = LOGGER.write() {
        *guard = None;
    }
}

/// # Safety
/// `s` is null or a valid NUL-terminated string.
unsafe fn lossy(s: *const c_char) -> String {
    if s.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
    }
}

type Handler = Box<dyn Fn(Event) + Send + Sync>;

/// # Safety
/// `user_data` is the `Handler` of a live engine.
unsafe fn deliver(user_data: *mut c_void, event: impl FnOnce() -> Option<Event>) {
    let handler = unsafe { &*(user_data as *const Handler) };
    let result = catch_unwind(AssertUnwindSafe(|| {
        if let Some(event) = event() {
            handler(event);
        }
    }));
    if result.is_err() {
        eprintln!("sigmo-calls-sys: an event handler panicked");
    }
}

unsafe extern "C" fn on_send_signal(user_data: *mut c_void, signal: *const ffi::Signal) {
    unsafe {
        deliver(user_data, || {
            let s = signal.as_ref()?;
            let message = match s.kind {
                0 => Signal::Offer {
                    media: media_from_c(s.media_type),
                    opaque: s.opaque.to_vec(),
                },
                1 => Signal::Answer {
                    opaque: s.opaque.to_vec(),
                },
                2 => {
                    let candidates = if s.candidates.is_null() {
                        &[][..]
                    } else {
                        std::slice::from_raw_parts(s.candidates, s.candidate_count)
                    };
                    Signal::Ice {
                        candidates: candidates.iter().map(|c| c.to_vec()).collect(),
                    }
                }
                3 => Signal::Hangup {
                    kind: HangupType::from_proto(s.hangup_type),
                    device_id: (s.hangup_device_id != 0).then_some(s.hangup_device_id),
                },
                4 => Signal::Busy,
                _ => return None,
            };
            Some(Event::Send {
                peer: lossy(s.peer_id),
                call_id: s.call_id,
                device_id: (s.device_id != 0).then_some(s.device_id),
                signal: message,
            })
        })
    }
}

unsafe extern "C" fn on_send_call_message(
    user_data: *mut c_void,
    recipient: ffi::Bytes,
    message: ffi::Bytes,
    urgency: i32,
) {
    unsafe {
        deliver(user_data, || {
            Some(Event::SendCallMessage {
                recipient_uuid: recipient.to_vec(),
                message: message.to_vec(),
                urgent: urgency != 0,
            })
        })
    }
}

fn end_reason(detail: i32) -> EndReason {
    match detail {
        0 => EndReason::LocalHangup,
        1 => EndReason::RemoteHangup,
        2 => EndReason::RemoteNeedPermission,
        3 => EndReason::AcceptedElsewhere,
        4 => EndReason::DeclinedElsewhere,
        5 => EndReason::BusyElsewhere,
        6 => EndReason::RemoteBusy,
        7 => EndReason::Glare,
        8 => EndReason::Recall,
        9 => EndReason::Timeout,
        10 => EndReason::InternalFailure,
        11 => EndReason::SignalingFailure,
        12 => EndReason::ConnectionFailure,
        13 => EndReason::Dropped,
        _ => EndReason::Other,
    }
}

fn reject_reason(detail: i32) -> RejectReason {
    match detail {
        1 => RejectReason::OfferExpired,
        2 => RejectReason::WhileActive,
        3 => RejectReason::OfferWithGlare,
        _ => RejectReason::GlareFailure,
    }
}

unsafe extern "C" fn on_call_state(user_data: *mut c_void, peer: *const c_char, call_id: u64, state: i32, detail: i32) {
    unsafe {
        deliver(user_data, || {
            let state = match state {
                0 => CallState::Incoming(media_from_c(detail)),
                1 => CallState::Outgoing(media_from_c(detail)),
                2 => CallState::Ringing,
                3 => CallState::Connected,
                4 => CallState::Reconnecting,
                5 => CallState::Ended(end_reason(detail)),
                6 => CallState::Rejected(reject_reason(detail)),
                7 => CallState::Concluded,
                _ => return None,
            };
            Some(Event::State {
                peer: lossy(peer),
                call_id,
                state,
            })
        })
    }
}

unsafe extern "C" fn on_remote_media(user_data: *mut c_void, peer: *const c_char, kind: i32, enabled: bool) {
    unsafe {
        deliver(user_data, || {
            let kind = match kind {
                0 => RemoteMedia::Audio,
                1 => RemoteMedia::Video,
                2 => RemoteMedia::Screen,
                _ => return None,
            };
            Some(Event::RemoteMedia {
                peer: lossy(peer),
                kind,
                enabled,
            })
        })
    }
}

unsafe extern "C" fn on_network_route(
    user_data: *mut c_void,
    peer: *const c_char,
    adapter: i32,
    local_relayed: bool,
    remote_relayed: bool,
) {
    unsafe {
        deliver(user_data, || {
            let adapter = match adapter {
                1 => Adapter::Ethernet,
                2 => Adapter::Wifi,
                3 => Adapter::Cellular,
                4 => Adapter::Vpn,
                5 => Adapter::Loopback,
                _ => Adapter::Unknown,
            };
            Some(Event::NetworkRoute {
                peer: lossy(peer),
                adapter,
                local_relayed,
                remote_relayed,
            })
        })
    }
}

unsafe extern "C" fn on_audio_levels(user_data: *mut c_void, peer: *const c_char, captured: u16, received: u16) {
    unsafe {
        deliver(user_data, || {
            Some(Event::AudioLevels {
                peer: lossy(peer),
                captured,
                received,
            })
        })
    }
}

unsafe extern "C" fn on_low_bandwidth(user_data: *mut c_void, peer: *const c_char, recovered: bool) {
    unsafe {
        deliver(user_data, || {
            Some(Event::LowBandwidthForVideo {
                peer: lossy(peer),
                recovered,
            })
        })
    }
}

/// A RingRTC engine (CallManager and PeerConnectionFactory) in `libsigmo_calls.so`. All methods may be called from
/// any thread, but not from inside an event handler. Dropping it ends any call; no event comes after the drop.
pub struct Engine {
    api: &'static Api,
    raw: *mut ffi::Engine,
    handler: *mut Handler,
}

// SAFETY: the C interface is thread-safe; the handler is Send + Sync.
unsafe impl Send for Engine {}
unsafe impl Sync for Engine {}

impl Engine {
    /// Creates an engine whose events go to `handler`.
    pub fn new(config: &EngineConfig, handler: impl Fn(Event) + Send + Sync + 'static) -> Result<Engine> {
        let api = api()?;
        let field_trials = cstring(&config.field_trials)?;
        let (audio, tone_hz) = match config.audio {
            Audio::Devices => (0, 0),
            Audio::Tone { hz } => (1, hz),
        };
        let c_config = ffi::EngineConfig {
            audio,
            tone_hz,
            camera: match config.camera {
                Camera::Frames => 0,
                Camera::Pattern => 1,
            },
            main: config.main,
            field_trials: field_trials.as_ptr(),
        };
        let callbacks = ffi::Callbacks {
            send_signal: Some(on_send_signal),
            send_call_message: Some(on_send_call_message),
            call_state: Some(on_call_state),
            remote_media: Some(on_remote_media),
            network_route: Some(on_network_route),
            audio_levels: Some(on_audio_levels),
            low_bandwidth_for_video: Some(on_low_bandwidth),
            group: group::callbacks(),
        };
        let handler: *mut Handler = Box::into_raw(Box::new(Box::new(handler)));
        let mut raw = std::ptr::null_mut();
        // SAFETY: valid pointers; the handler lives until engine_free returned (Drop).
        let code = unsafe { (api.engine_new)(&c_config, &callbacks, handler.cast(), &mut raw) };
        if code != ffi::OK || raw.is_null() {
            // SAFETY: the library did not keep the handler.
            drop(unsafe { Box::from_raw(handler) });
            check(code)?;
            return Err(Error::Failed);
        }
        Ok(Engine { api, raw, handler })
    }

    /// The own ACI as 16 bytes.
    pub fn set_self_uuid(&self, uuid: &[u8]) -> Result<()> {
        check(unsafe { (self.api.set_self_uuid)(self.raw, ffi::Bytes::of(uuid)) })
    }

    /// TURN servers for the calls proceeding from now on.
    pub fn set_ice_servers(&self, servers: &[IceServer]) -> Result<()> {
        let mut strings = Vec::new();
        let mut urls = Vec::new();
        for s in servers {
            strings.push((cstring(&s.username)?, cstring(&s.password)?, cstring(&s.hostname)?));
            urls.push(s.urls.iter().map(|u| cstring(u)).collect::<Result<Vec<_>>>()?);
        }
        let url_ptrs: Vec<Vec<*const c_char>> = urls
            .iter()
            .map(|list| list.iter().map(|u| u.as_ptr()).collect())
            .collect();
        let c_servers: Vec<ffi::IceServer> = strings
            .iter()
            .zip(&url_ptrs)
            .map(|((user, pass, host), list)| ffi::IceServer {
                username: user.as_ptr(),
                password: pass.as_ptr(),
                hostname: host.as_ptr(),
                urls: list.as_ptr(),
                url_count: list.len(),
            })
            .collect();
        check(unsafe { (self.api.set_ice_servers)(self.raw, c_servers.as_ptr(), c_servers.len()) })
    }

    /// Starts an outgoing call; it reports `Outgoing`, then call [`Engine::proceed`].
    pub fn start(&self, peer: &str, media: Media, local_device_id: u32) -> Result<CallId> {
        let peer = cstring(peer)?;
        let mut call_id = 0;
        check(unsafe {
            (self.api.start)(
                self.raw,
                peer.as_ptr(),
                media_to_c(media),
                local_device_id,
                &mut call_id,
            )
        })?;
        Ok(call_id)
    }

    /// Continues a call after `Outgoing` or `Incoming`. `hide_ip`: relayed connections only. `audio_levels`:
    /// interval of [`Event::AudioLevels`] (at least 200 ms, RingRTC's tick), `None` for none.
    pub fn proceed(
        &self,
        call_id: CallId,
        hide_ip: bool,
        data_mode: DataMode,
        audio_levels: Option<Duration>,
    ) -> Result<()> {
        let interval = audio_levels.map_or(0, |d| d.as_millis().clamp(1, u32::MAX as u128) as u32);
        let mode = match data_mode {
            DataMode::Low => 0,
            DataMode::Normal => 1,
        };
        check(unsafe { (self.api.proceed)(self.raw, call_id, hide_ip, mode, interval) })
    }

    pub fn accept(&self, call_id: CallId) -> Result<()> {
        check(unsafe { (self.api.accept)(self.raw, call_id) })
    }

    /// Drops the call without telling the remote.
    pub fn drop_call(&self, call_id: CallId) -> Result<()> {
        check(unsafe { (self.api.drop_call)(self.raw, call_id) })
    }

    /// Hangs up the active call; declines a ringing incoming call.
    pub fn hangup(&self) -> Result<()> {
        check(unsafe { (self.api.hangup)(self.raw) })
    }

    pub fn message_sent(&self, call_id: CallId) -> Result<()> {
        check(unsafe { (self.api.message_sent)(self.raw, call_id) })
    }

    pub fn message_send_failed(&self, call_id: CallId) -> Result<()> {
        check(unsafe { (self.api.message_send_failed)(self.raw, call_id) })
    }

    pub fn received_offer(&self, offer: &ReceivedOffer<'_>) -> Result<()> {
        let peer = cstring(offer.peer)?;
        check(unsafe {
            (self.api.received_offer)(
                self.raw,
                peer.as_ptr(),
                offer.sender_device_id,
                offer.local_device_id,
                offer.age.as_millis().min(u64::MAX as u128) as u64,
                offer.call_id,
                media_to_c(offer.media),
                ffi::Bytes::of(offer.opaque),
                ffi::Bytes::of(offer.sender_identity_key),
                ffi::Bytes::of(offer.local_identity_key),
            )
        })
    }

    pub fn received_answer(&self, answer: &ReceivedAnswer<'_>) -> Result<()> {
        let peer = cstring(answer.peer)?;
        check(unsafe {
            (self.api.received_answer)(
                self.raw,
                peer.as_ptr(),
                answer.sender_device_id,
                answer.call_id,
                ffi::Bytes::of(answer.opaque),
                ffi::Bytes::of(answer.sender_identity_key),
                ffi::Bytes::of(answer.local_identity_key),
            )
        })
    }

    pub fn received_ice(
        &self,
        peer: &str,
        sender_device_id: u32,
        call_id: CallId,
        candidates: &[Vec<u8>],
    ) -> Result<()> {
        let peer = cstring(peer)?;
        let c: Vec<ffi::Bytes> = candidates.iter().map(|c| ffi::Bytes::of(c)).collect();
        check(unsafe {
            (self.api.received_ice)(self.raw, peer.as_ptr(), sender_device_id, call_id, c.as_ptr(), c.len())
        })
    }

    pub fn received_hangup(
        &self,
        peer: &str,
        sender_device_id: u32,
        call_id: CallId,
        kind: HangupType,
        device_id: Option<u32>,
    ) -> Result<()> {
        let peer = cstring(peer)?;
        check(unsafe {
            (self.api.received_hangup)(
                self.raw,
                peer.as_ptr(),
                sender_device_id,
                call_id,
                kind.to_proto(),
                device_id.unwrap_or(0),
            )
        })
    }

    pub fn received_busy(&self, peer: &str, sender_device_id: u32, call_id: CallId) -> Result<()> {
        let peer = cstring(peer)?;
        check(unsafe { (self.api.received_busy)(self.raw, peer.as_ptr(), sender_device_id, call_id) })
    }

    /// CallMessage.opaque (group calls).
    pub fn received_call_message(
        &self,
        sender_uuid: &[u8],
        sender_device_id: u32,
        local_device_id: u32,
        message: &[u8],
        age: Duration,
    ) -> Result<()> {
        check(unsafe {
            (self.api.received_call_message)(
                self.raw,
                ffi::Bytes::of(sender_uuid),
                sender_device_id,
                local_device_id,
                ffi::Bytes::of(message),
                age.as_millis().min(u64::MAX as u128) as u64,
            )
        })
    }

    /// Microphone on/off.
    pub fn set_audio_enabled(&self, enabled: bool) -> Result<()> {
        check(unsafe { (self.api.set_audio_enabled)(self.raw, enabled) })
    }

    /// Camera on/off.
    pub fn set_video_enabled(&self, enabled: bool) -> Result<()> {
        check(unsafe { (self.api.set_video_enabled)(self.raw, enabled) })
    }

    /// The main engine's received video shows a moving test picture of `width` x `height` for the device
    /// `demux_id` (demo group calls without an SFU); 0 x 0 stops it.
    pub fn video_test_remote(&self, demux_id: u32, width: u32, height: u32) -> Result<()> {
        check(unsafe { (self.api.video_test_remote)(self.raw, demux_id, width, height) })
    }

    pub fn set_data_mode(&self, mode: DataMode) -> Result<()> {
        let mode = match mode {
            DataMode::Low => 0,
            DataMode::Normal => 1,
        };
        check(unsafe { (self.api.set_data_mode)(self.raw, mode) })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: after engine_free returned no callback uses the handler any more.
        unsafe {
            (self.api.engine_free)(self.raw);
            drop(Box::from_raw(self.handler));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_library_is_unavailable() {
        // Only meaningful where the library is not installed; the variable is read once per process.
        if std::env::var_os("SIGMO_CALLS_LIBRARY").is_none() && available().is_err() {
            let e = Engine::new(
                &EngineConfig {
                    audio: Audio::Tone { hz: 440 },
                    camera: Camera::Frames,
                    main: false,
                    field_trials: String::new(),
                },
                |_| {},
            );
            assert!(matches!(e, Err(Error::Unavailable(_))));
        }
    }

    #[test]
    fn hangup_types_follow_the_protobuf() {
        for n in 0..5 {
            assert_eq!(HangupType::from_proto(n).to_proto(), n);
        }
        assert_eq!(HangupType::from_proto(42), HangupType::Normal);
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
//! libsigmo_calls.so: RingRTC (CallManager with its native platform) and Signal's WebRTC behind the C interface
//! of `include/sigmo_calls.h`, which documents the functions. The binding follows RingRTC's `electron.rs`, the one
//! Signal Desktop uses: an engine per CallManager, events copied out of RingRTC's threads to the caller, video
//! frames as bytes. Only the `#[no_mangle]` functions `sigmo_calls_*` are exported.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::Duration;

use ringrtc::common::{CallConfig, CallEndReason, CallId, CallMediaType, DataMode, DeviceId};
use ringrtc::core::call_manager::CallManager;
use ringrtc::core::endpoint::{IceConfig, LocalMedia};
use ringrtc::core::{group_call, signaling};
use ringrtc::lite::http;
use ringrtc::lite::sfu::UserId;
use ringrtc::native::{CallState, CallStateHandler, NativeCallContext, NativePlatform, RejectReason, SignalingSender};
use ringrtc::webrtc::media::{
    AudioTrack, VideoFrame, VideoPixelFormat, VideoRotation, VideoSink, VideoSource, VideoTrack,
};
use ringrtc::webrtc::peer_connection::AudioLevel;
use ringrtc::webrtc::peer_connection_factory::{AudioConfig, IceServer, IceServers, PeerConnectionFactory};
use ringrtc::webrtc::peer_connection_observer::{NetworkAdapterType, NetworkRoute};

macro_rules! error {
    ($($arg:tt)*) => { log::error!(target: "sigmo_calls", $($arg)*) };
}
macro_rules! warn {
    ($($arg:tt)*) => { log::warn!(target: "sigmo_calls", $($arg)*) };
}
macro_rules! info {
    ($($arg:tt)*) => { log::info!(target: "sigmo_calls", $($arg)*) };
}

mod group;

const API_VERSION: u32 = 4;

const OK: i32 = 0;
const ERR_INVALID_ARGUMENT: i32 = 1;
const ERR_NO_CALL: i32 = 2;
const ERR_FAILED: i32 = 4;

// RingRTC's connection tick, the shortest interval of audio levels.
const AUDIO_LEVELS_TICK_MS: u32 = 200;

// Sizes of video sent to the remote, as Signal Desktop (larger camera frames are scaled down).
const MAX_VIDEO_WIDTH: u16 = 960;
const MAX_VIDEO_HEIGHT: u16 = 720;
const MAX_VIDEO_FPS: u8 = 30;
/// The largest width or height of a frame the C side hands over (camera frames, test pictures).
const MAX_FRAME_SIDE: u32 = 8192;

// The test picture of SIGMO_CALLS_CAMERA_PATTERN: size (4:3 as calls send it) and frame interval (15 per second).
const PATTERN_WIDTH: u32 = 640;
const PATTERN_HEIGHT: u32 = 480;
const PATTERN_INTERVAL: Duration = Duration::from_millis(66);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SigmoCallsBytes {
    data: *const u8,
    len: usize,
}

impl SigmoCallsBytes {
    fn of(b: &[u8]) -> Self {
        SigmoCallsBytes { data: b.as_ptr(), len: b.len() }
    }

    /// # Safety
    /// `data` points to `len` readable bytes unless it is null or `len` is 0.
    unsafe fn to_vec(self) -> Vec<u8> {
        if self.data.is_null() || self.len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(self.data, self.len) }.to_vec()
        }
    }
}

#[repr(C)]
pub struct SigmoCallsSignal {
    kind: i32,
    peer_id: *const c_char,
    call_id: u64,
    device_id: u32,
    media_type: i32,
    opaque: SigmoCallsBytes,
    candidates: *const SigmoCallsBytes,
    candidate_count: usize,
    hangup_type: i32,
    hangup_device_id: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SigmoCallsCallbacks {
    send_signal: Option<unsafe extern "C" fn(*mut c_void, *const SigmoCallsSignal)>,
    send_call_message: Option<unsafe extern "C" fn(*mut c_void, SigmoCallsBytes, SigmoCallsBytes, i32)>,
    call_state: Option<unsafe extern "C" fn(*mut c_void, *const c_char, u64, i32, i32)>,
    remote_media: Option<unsafe extern "C" fn(*mut c_void, *const c_char, i32, bool)>,
    network_route: Option<unsafe extern "C" fn(*mut c_void, *const c_char, i32, bool, bool)>,
    audio_levels: Option<unsafe extern "C" fn(*mut c_void, *const c_char, u16, u16)>,
    low_bandwidth_for_video: Option<unsafe extern "C" fn(*mut c_void, *const c_char, bool)>,
    /// The group call callbacks follow in the C struct; all are function pointers, so the nested struct has the
    /// same layout as the fields one after another.
    group: group::GroupCallbacks,
}

#[repr(C)]
pub struct SigmoCallsEngineConfig {
    audio: i32,
    tone_hz: u32,
    camera: i32,
    main: bool,
    field_trials: *const c_char,
}

#[repr(C)]
pub struct SigmoCallsIceServer {
    username: *const c_char,
    password: *const c_char,
    hostname: *const c_char,
    urls: *const *const c_char,
    url_count: usize,
}

type LogFn = unsafe extern "C" fn(*mut c_void, i32, *const c_char, *const c_char);
type RemoteVideoFn = unsafe extern "C" fn(*mut c_void, u32, u32, u32, *const u8, usize);

/// The caller's `user_data`; the caller vouches that callbacks may use it from any thread.
#[derive(Clone, Copy)]
struct UserData(*mut c_void);
// SAFETY: see the threads section of sigmo_calls.h.
unsafe impl Send for UserData {}
unsafe impl Sync for UserData {}

/// Runs `f` and turns a panic into `ERR_FAILED` (a panic must not unwind into C).
fn guard(f: impl FnOnce() -> i32) -> i32 {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        error!("sigmo-calls: panic in an interface function");
        ERR_FAILED
    })
}

/// # Safety
/// `s` is null or a NUL-terminated string.
unsafe fn str_arg<'a>(s: *const c_char) -> Option<&'a str> {
    if s.is_null() {
        None
    } else {
        unsafe { CStr::from_ptr(s) }.to_str().ok()
    }
}

fn media_type(value: i32) -> Option<CallMediaType> {
    match value {
        0 => Some(CallMediaType::Audio),
        1 => Some(CallMediaType::Video),
        _ => None,
    }
}

fn data_mode(value: i32) -> Option<DataMode> {
    match value {
        0 => Some(DataMode::Low),
        1 => Some(DataMode::Normal),
        _ => None,
    }
}

// Logging: one sink for the process (RingRTC logs through the log crate, WebRTC's own log goes there as well).

static LOG_SINK: RwLock<Option<(LogFn, UserData)>> = RwLock::new(None);

struct Forward;

/// WebRTC's own log lines (forwarded by RingRTC under this target) are one level lower: every call brings a few
/// harmless warnings.
const WEBRTC_TARGET: &str = "ringrtc::webrtc::logging";

fn level(metadata: &log::Metadata) -> log::Level {
    match (metadata.target() == WEBRTC_TARGET, metadata.level()) {
        (true, log::Level::Warn) => log::Level::Info,
        (true, log::Level::Info) => log::Level::Debug,
        (true, log::Level::Debug) => log::Level::Trace,
        (_, level) => level,
    }
}

impl log::Log for Forward {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        level(metadata) <= log::max_level()
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let Ok(sink) = LOG_SINK.read() else { return };
        let Some((f, user_data)) = *sink else { return };
        let target = CString::new(record.target()).unwrap_or_default();
        // IP addresses, ICE passwords and candidate foundations made unrecognizable (RingRTC's redaction, active in
        // every build through the profile settings of core/Cargo.toml).
        let message = ringrtc::core::util::redact_string(record.args().to_string()).replace('\0', " ");
        let message = CString::new(message).unwrap_or_default();
        // SAFETY: valid strings for the duration of the call; the caller's function and data.
        unsafe { f(user_data.0, level(record.metadata()) as i32, target.as_ptr(), message.as_ptr()) };
    }

    fn flush(&self) {}
}

static FORWARD: Forward = Forward;

fn init_logging() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        if log::set_logger(&FORWARD).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
            // WebRTC filters by its own severity before formatting; Info is still quiet during calls.
            ringrtc::webrtc::logging::set_logger(log::LevelFilter::Info);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn sigmo_calls_api_version() -> u32 {
    API_VERSION
}

#[unsafe(no_mangle)]
pub extern "C" fn sigmo_calls_set_logger(f: Option<LogFn>, user_data: *mut c_void, max_level: i32) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        init_logging();
        if let Ok(mut sink) = LOG_SINK.write() {
            *sink = f.map(|f| (f, UserData(user_data)));
        }
        log::set_max_level(match (f.is_some(), max_level) {
            (false, _) | (_, ..=0) => log::LevelFilter::Off,
            (_, 1) => log::LevelFilter::Error,
            (_, 2) => log::LevelFilter::Warn,
            (_, 3) => log::LevelFilter::Info,
            (_, 4) => log::LevelFilter::Debug,
            _ => log::LevelFilter::Trace,
        });
    }));
}

// Events from RingRTC's threads to the caller's callbacks.

struct Registered {
    callbacks: SigmoCallsCallbacks,
    user_data: UserData,
}

/// The callbacks of one engine. `close` waits for running callbacks and stops further ones.
struct Reporter {
    registered: RwLock<Option<Registered>>,
    /// The engine, for work that must not run on RingRTC's threads.
    engine: Mutex<Weak<Shared>>,
}

impl Reporter {
    fn with(&self, f: impl FnOnce(&SigmoCallsCallbacks, *mut c_void)) {
        if let Ok(registered) = self.registered.read() {
            if let Some(r) = registered.as_ref() {
                f(&r.callbacks, r.user_data.0);
            }
        }
    }

    fn close(&self) {
        if let Ok(mut registered) = self.registered.write() {
            *registered = None;
        }
    }

    fn with_peer(&self, peer: &str, f: impl FnOnce(&SigmoCallsCallbacks, *mut c_void, *const c_char)) {
        let peer = CString::new(peer).unwrap_or_default();
        self.with(|cb, user_data| f(cb, user_data, peer.as_ptr()));
    }
}

/// Handle given to RingRTC's platform (which wants boxed trait objects).
#[derive(Clone)]
struct Events(Arc<Reporter>);

fn end_reason(reason: CallEndReason) -> i32 {
    match reason {
        CallEndReason::LocalHangup => 0,
        CallEndReason::RemoteHangup => 1,
        CallEndReason::RemoteHangupNeedPermission => 2,
        CallEndReason::RemoteHangupAccepted => 3,
        CallEndReason::RemoteHangupDeclined => 4,
        CallEndReason::RemoteHangupBusy => 5,
        CallEndReason::RemoteBusy => 6,
        CallEndReason::RemoteGlare => 7,
        CallEndReason::RemoteReCall => 8,
        CallEndReason::Timeout => 9,
        CallEndReason::InternalFailure => 10,
        CallEndReason::SignalingFailure => 11,
        CallEndReason::ConnectionFailure => 12,
        CallEndReason::AppDroppedCall => 13,
        _ => 14,
    }
}

fn adapter(kind: NetworkAdapterType) -> i32 {
    match kind {
        NetworkAdapterType::Ethernet => 1,
        NetworkAdapterType::Wifi => 2,
        NetworkAdapterType::Vpn => 4,
        NetworkAdapterType::Loopback => 5,
        k if k.is_cellular() => 3,
        _ => 0,
    }
}

impl SignalingSender for Events {
    fn send_signaling(
        &self,
        recipient_id: &str,
        call_id: CallId,
        receiver_device_id: Option<DeviceId>,
        message: signaling::Message,
    ) -> ringrtc::common::Result<()> {
        let mut signal = SigmoCallsSignal {
            kind: 0,
            peer_id: std::ptr::null(),
            call_id: call_id.as_u64(),
            device_id: receiver_device_id.unwrap_or(0),
            media_type: 0,
            opaque: SigmoCallsBytes::of(&[]),
            candidates: std::ptr::null(),
            candidate_count: 0,
            hangup_type: 0,
            hangup_device_id: 0,
        };
        let candidates: Vec<SigmoCallsBytes>;
        match &message {
            signaling::Message::Offer(offer) => {
                signal.kind = 0;
                signal.media_type = offer.call_media_type as i32;
                signal.opaque = SigmoCallsBytes::of(&offer.opaque);
            }
            signaling::Message::Answer(answer) => {
                signal.kind = 1;
                signal.opaque = SigmoCallsBytes::of(&answer.opaque);
            }
            signaling::Message::Ice(ice) => {
                signal.kind = 2;
                candidates = ice.candidates.iter().map(|c| SigmoCallsBytes::of(&c.opaque)).collect();
                signal.candidates = candidates.as_ptr();
                signal.candidate_count = candidates.len();
            }
            signaling::Message::Hangup(hangup) => {
                let (kind, device_id) = hangup.to_type_and_device_id();
                signal.kind = 3;
                signal.hangup_type = kind as i32;
                signal.hangup_device_id = device_id.unwrap_or(0);
            }
            signaling::Message::Busy => signal.kind = 4,
        }
        self.0.with_peer(recipient_id, |cb, user_data, peer| {
            if let Some(f) = cb.send_signal {
                signal.peer_id = peer;
                // SAFETY: the struct and everything it points to live during the call.
                unsafe { f(user_data, &signal) };
            }
        });
        Ok(())
    }

    fn send_call_message(
        &self,
        recipient_id: UserId,
        message: Vec<u8>,
        urgency: group_call::SignalingMessageUrgency,
    ) -> ringrtc::common::Result<()> {
        self.0.with(|cb, user_data| {
            if let Some(f) = cb.send_call_message {
                // SAFETY: buffers live during the call.
                unsafe { f(user_data, SigmoCallsBytes::of(&recipient_id), SigmoCallsBytes::of(&message), urgency_to_c(urgency)) };
            }
        });
        Ok(())
    }

    fn send_call_message_to_group(
        &self,
        group_id: group_call::GroupId,
        message: Vec<u8>,
        urgency: group_call::SignalingMessageUrgency,
        recipients_override: std::collections::HashSet<UserId>,
    ) -> ringrtc::common::Result<()> {
        let recipients: Vec<UserId> = recipients_override.into_iter().collect();
        self.send_to_group(&group_id, &message, urgency, &recipients);
        Ok(())
    }

    fn send_call_message_to_adhoc_group(
        &self,
        _message: Vec<u8>,
        _urgency: group_call::SignalingMessageUrgency,
        _expiration: u64,
        _recipients_to_endorsements: std::collections::HashMap<UserId, Vec<u8>>,
    ) -> ringrtc::common::Result<()> {
        warn!("call links are not supported");
        Ok(())
    }
}

impl CallStateHandler for Events {
    fn handle_call_state(&self, remote_peer_id: &str, call_id: CallId, state: CallState) -> ringrtc::common::Result<()> {
        let (state, detail) = match state {
            CallState::Incoming(media) => (0, media as i32),
            CallState::Outgoing(media) => (1, media as i32),
            CallState::Ringing => (2, 0),
            CallState::Connected => {
                // The remote learns the microphone and camera state only from a connected call.
                // Not on RingRTC's thread, which the update waits for; the engine may be freed meanwhile.
                let engine = self.0.engine.lock().map(|e| e.clone()).unwrap_or_default();
                let spawned = std::thread::Builder::new().name("sigmo-sender-status".into()).spawn(move || {
                    if let Some(engine) = engine.upgrade() {
                        engine.send_sender_status();
                    }
                });
                if let Err(e) = spawned {
                    warn!("cannot send microphone and camera state: {e}");
                }
                (3, 0)
            }
            // RingRTC reports Connecting only after Reconnecting.
            CallState::Connecting => (4, 0),
            CallState::Ended(reason, _summary) => (5, end_reason(reason)),
            CallState::Rejected(reason) => (
                6,
                match reason {
                    RejectReason::GlareHandlingFailure => 0,
                    RejectReason::ReceivedOfferExpired { .. } => 1,
                    RejectReason::ReceivedOfferWhileActive => 2,
                    RejectReason::ReceivedOfferWithGlare => 3,
                },
            ),
            CallState::Concluded => (7, 0),
        };
        let call_id = call_id.as_u64();
        self.0.with_peer(remote_peer_id, |cb, user_data, peer| {
            if let Some(f) = cb.call_state {
                // SAFETY: valid string during the call.
                unsafe { f(user_data, peer, call_id, state, detail) };
            }
        });
        Ok(())
    }

    fn handle_remote_audio_state(&self, remote_peer_id: &str, enabled: bool) -> ringrtc::common::Result<()> {
        self.remote_media(remote_peer_id, 0, enabled)
    }

    fn handle_remote_video_state(&self, remote_peer_id: &str, enabled: bool) -> ringrtc::common::Result<()> {
        self.remote_media(remote_peer_id, 1, enabled)
    }

    fn handle_remote_sharing_screen(&self, remote_peer_id: &str, enabled: bool) -> ringrtc::common::Result<()> {
        self.remote_media(remote_peer_id, 2, enabled)
    }

    fn handle_network_route(&self, remote_peer_id: &str, route: NetworkRoute) -> ringrtc::common::Result<()> {
        self.0.with_peer(remote_peer_id, |cb, user_data, peer| {
            if let Some(f) = cb.network_route {
                // SAFETY: valid string during the call.
                unsafe { f(user_data, peer, adapter(route.local_adapter_type), route.local_relayed, route.remote_relayed) };
            }
        });
        Ok(())
    }

    fn handle_audio_levels(
        &self,
        remote_peer_id: &str,
        captured_level: AudioLevel,
        received_level: AudioLevel,
    ) -> ringrtc::common::Result<()> {
        self.0.with_peer(remote_peer_id, |cb, user_data, peer| {
            if let Some(f) = cb.audio_levels {
                // SAFETY: valid string during the call.
                unsafe { f(user_data, peer, captured_level, received_level) };
            }
        });
        Ok(())
    }

    fn handle_low_bandwidth_for_video(&self, remote_peer_id: &str, recovered: bool) -> ringrtc::common::Result<()> {
        self.0.with_peer(remote_peer_id, |cb, user_data, peer| {
            if let Some(f) = cb.low_bandwidth_for_video {
                // SAFETY: valid string during the call.
                unsafe { f(user_data, peer, recovered) };
            }
        });
        Ok(())
    }
}

impl Events {
    fn remote_media(&self, remote_peer_id: &str, kind: i32, enabled: bool) -> ringrtc::common::Result<()> {
        self.0.with_peer(remote_peer_id, |cb, user_data, peer| {
            if let Some(f) = cb.remote_media {
                // SAFETY: valid string during the call.
                unsafe { f(user_data, peer, kind, enabled) };
            }
        });
        Ok(())
    }
}

// Video of the main engine.

static MAIN_ENGINE: RwLock<Option<Weak<Shared>>> = RwLock::new(None);
/// RingRTC polls the audio levels every 200 ms tick; shorter intervals would never fire. 0: no levels.
fn levels_interval(ms: u32) -> Option<Duration> {
    (ms > 0).then(|| Duration::from_millis(ms.max(AUDIO_LEVELS_TICK_MS).into()))
}

/// The urgency of a call message for the C side: 0 droppable, 1 handle at once.
fn urgency_to_c(urgency: group_call::SignalingMessageUrgency) -> i32 {
    match urgency {
        group_call::SignalingMessageUrgency::Droppable => 0,
        group_call::SignalingMessageUrgency::HandleImmediately => 1,
    }
}

/// The sink of received video, called with the demux id of the sending device.
static VIDEO_SINK: RwLock<Option<(RemoteVideoFn, UserData)>> = RwLock::new(None);

/// Hands frames received by the main engine to the sink of the C++ side, upright and packed.
#[derive(Clone)]
struct MainVideoSink;

impl VideoSink for MainVideoSink {
    fn on_video_frame(&self, demux_id: u32, frame: VideoFrame) {
        let Ok(sink) = VIDEO_SINK.read() else { return };
        let Some((f, user_data)) = *sink else { return };
        let frame = frame.apply_rotation();
        let (w, h) = (frame.width(), frame.height());
        // A scaled copy to the same size is a new I420 buffer of WebRTC (I420Buffer::Create): Y, U and V packed one
        // after the other with strides w and (w+1)/2. Decoded frames have padded rows, and RingRTC's `as_i420`
        // checks only that U follows Y.
        let frame = frame.scale(w, h);
        let Some(data) = frame.as_i420() else { return };
        let (cw, ch) = (w.div_ceil(2) as usize, h.div_ceil(2) as usize);
        let len = w as usize * h as usize + 2 * cw * ch;
        // SAFETY: the packed buffer of the copy above holds `len` bytes from the start of Y.
        unsafe { f(user_data.0, demux_id, w, h, data.as_ptr(), len) };
    }

    fn box_clone(&self) -> Box<dyn VideoSink> {
        Box::new(self.clone())
    }
}

// Engines.

/// What an engine shares with work on other threads.
struct Shared {
    call_manager: CallManager<NativePlatform>,
    outgoing_audio_track: AudioTrack,
    outgoing_video_track: VideoTrack,
    outgoing_video_source: VideoSource,
    ice_servers: Mutex<Vec<IceServer>>,
    audio_enabled: Mutex<bool>,
    video_enabled: Mutex<bool>,
    /// Group call clients of the engine (at most one joins at a time).
    group_clients: Mutex<Vec<u32>>,
    main: bool,
    /// Test pictures shown as received video: demux id -> size (`sigmo_calls_video_test_remote`).
    remote_test_pictures: Mutex<HashMap<u32, (u32, u32)>>,
}

impl Shared {
    fn call_manager(&self) -> CallManager<NativePlatform> {
        self.call_manager.clone()
    }

    fn audio_on(&self) -> bool {
        self.audio_enabled.lock().map(|g| *g).unwrap_or(true)
    }

    fn video_on(&self) -> bool {
        self.video_enabled.lock().map(|g| *g).unwrap_or(false)
    }

    fn group_clients(&self) -> Vec<u32> {
        self.group_clients.lock().map(|g| g.clone()).unwrap_or_default()
    }

    fn has_group_client(&self, client: u32) -> bool {
        self.group_clients().contains(&client)
    }

    fn add_group_client(&self, client: u32) {
        if let Ok(mut g) = self.group_clients.lock() {
            g.push(client);
        }
    }

    /// Whether the client was there.
    fn remove_group_client(&self, client: u32) -> bool {
        let Ok(mut g) = self.group_clients.lock() else { return false };
        let before = g.len();
        g.retain(|c| *c != client);
        g.len() != before
    }

    /// The sink of received video: the C++ side's for the main engine, none for others.
    fn video_sink(&self) -> Option<Box<dyn VideoSink>> {
        if self.main { Some(Box::new(MainVideoSink)) } else { None }
    }

    fn send_sender_status(&self) {
        let (audio_enabled, video_enabled) = (self.audio_on(), self.video_on());
        if let Ok(mut connection) = self.call_manager.active_connection() {
            if let Err(e) = connection.update_sender_status(signaling::SenderStatus {
                audio_enabled: Some(audio_enabled),
                video_enabled: Some(video_enabled),
                ..Default::default()
            }) {
                warn!("cannot send microphone and camera state: {e}");
            }
        }
    }
}

pub struct SigmoCallsEngine {
    shared: Arc<Shared>,
    reporter: Arc<Reporter>,
}

impl SigmoCallsEngine {
    fn new(config: &SigmoCallsEngineConfig, callbacks: SigmoCallsCallbacks, user_data: UserData) -> Result<Self, i32> {
        // SAFETY: null or a string, as documented.
        let field_trials = match unsafe { str_arg(config.field_trials) } {
            Some(s) => s,
            None if config.field_trials.is_null() => "",
            None => return Err(ERR_INVALID_ARGUMENT),
        };
        let audio_config = match config.audio {
            0 => AudioConfig::default(),
            // A tone needs no echo cancellation, noise suppression (which would take a steady tone for noise) or gain
            // control.
            1 => AudioConfig {
                high_pass_filter_enabled: false,
                aec_enabled: false,
                ns_enabled: false,
                agc_enabled: false,
                tone_hz: Some(config.tone_hz),
            },
            _ => return Err(ERR_INVALID_ARGUMENT),
        };
        let pattern = match config.camera {
            0 => false,
            1 => true,
            _ => return Err(ERR_INVALID_ARGUMENT),
        };
        // Held while the engine is made: two main engines created at once cannot both pass the check.
        let mut main_slot = if config.main {
            let slot = MAIN_ENGINE.write().map_err(|_| ERR_FAILED)?;
            if slot.as_ref().is_some_and(|m| m.strong_count() > 0) {
                error!("there is a main engine already");
                return Err(ERR_INVALID_ARGUMENT);
            }
            Some(slot)
        } else {
            None
        };
        let reporter = Arc::new(Reporter {
            registered: RwLock::new(Some(Registered { callbacks, user_data })),
            engine: Mutex::new(Weak::new()),
        });
        let events = Events(reporter.clone());
        let fail = |what: &str, e: anyhow::Error| {
            error!("cannot create {what}: {e}");
            ERR_FAILED
        };

        let factory =
            PeerConnectionFactory::new(&audio_config, false, field_trials, None).map_err(|e| fail("WebRTC", e))?;
        info!("audio backend: {:?}", factory.audio_backend());
        let outgoing_audio_track = factory.create_outgoing_audio_track().map_err(|e| fail("audio track", e))?;
        let outgoing_video_source = factory.create_outgoing_video_source().map_err(|e| fail("video source", e))?;
        let outgoing_video_track = factory
            .create_outgoing_video_track(&outgoing_video_source)
            .map_err(|e| fail("video track", e))?;
        outgoing_audio_track.set_enabled(true);
        outgoing_video_track.set_enabled(false);
        outgoing_video_source.adapt_output_format(MAX_VIDEO_WIDTH, MAX_VIDEO_HEIGHT, MAX_VIDEO_FPS);

        let platform = NativePlatform::new(
            Box::new(events.clone()),
            // The caller reports each sent message (sigmo_calls_message_sent).
            false,
            Box::new(events.clone()),
            Box::new(events.clone()),
        );
        let call_manager = CallManager::new(platform, http::DelegatingClient::new(events), factory, None)
            .map_err(|e| fail("call manager", e))?;

        let shared = Arc::new(Shared {
            call_manager,
            outgoing_audio_track,
            outgoing_video_track,
            outgoing_video_source,
            ice_servers: Mutex::new(Vec::new()),
            audio_enabled: Mutex::new(true),
            video_enabled: Mutex::new(false),
            group_clients: Mutex::new(Vec::new()),
            main: config.main,
            remote_test_pictures: Mutex::new(HashMap::new()),
        });
        if let Ok(mut engine) = reporter.engine.lock() {
            *engine = Arc::downgrade(&shared);
        }
        if let Some(slot) = main_slot.as_mut() {
            **slot = Some(Arc::downgrade(&shared));
        }
        drop(main_slot);
        if pattern {
            send_test_pattern(Arc::downgrade(&shared));
        }
        Ok(SigmoCallsEngine { shared, reporter })
    }
}

/// The moving test picture: colored bars that move to the left and a white square that moves to the right. `hue`
/// shifts the bars, so that several pictures can be told apart.
struct Pattern {
    w: usize,
    h: usize,
    hue: usize,
    n: usize,
    frame: Vec<u8>,
}

impl Pattern {
    fn new(w: u32, h: u32, hue: usize) -> Self {
        let (w, h) = (w.max(2) as usize, h.max(2) as usize);
        let frame = vec![0u8; w * h + 2 * w.div_ceil(2) * h.div_ceil(2)];
        Pattern { w, h, hue, n: 0, frame }
    }

    /// The next picture, packed I420.
    fn next(&mut self) -> VideoFrame {
        // Y, U, V of the bars (white, yellow, cyan, green, magenta, red, blue).
        const BARS: [(u8, u8, u8); 7] =
            [(235, 128, 128), (210, 16, 146), (170, 166, 16), (145, 54, 34), (106, 202, 222), (81, 90, 240), (41, 240, 110)];
        let (w, h, n) = (self.w, self.h, self.n);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let shift = n * 4 + self.hue * w / BARS.len();
        let bar = |x: usize| BARS[((x + shift) * BARS.len() / w) % BARS.len()];
        let square = (h / 8).max(2);
        let (sx, sy) = ((n * 6) % (w.saturating_sub(square).max(1)), (h - square) / 2);
        let (y_plane, uv) = self.frame.split_at_mut(w * h);
        let (u_plane, v_plane) = uv.split_at_mut(cw * ch);
        for y in 0..h {
            for x in 0..w {
                let inside = (sx..sx + square).contains(&x) && (sy..sy + square).contains(&y);
                y_plane[y * w + x] = if inside { 255 } else { bar(x).0 };
            }
        }
        for y in 0..ch {
            for x in 0..cw {
                let inside = (sx..sx + square).contains(&(x * 2)) && (sy..sy + square).contains(&(y * 2));
                let (_, u, v) = if inside { (0, 128, 128) } else { bar(x * 2) };
                u_plane[y * cw + x] = u;
                v_plane[y * cw + x] = v;
            }
        }
        self.n += 1;
        VideoFrame::copy_from_slice(w as u32, h as u32, VideoPixelFormat::I420, &self.frame)
    }
}

/// Sends the moving test picture of SIGMO_CALLS_CAMERA_PATTERN while the engine's video is enabled, until the
/// engine is gone.
fn send_test_pattern(shared: Weak<Shared>) {
    let spawned = std::thread::Builder::new().name("sigmo-test-camera".into()).spawn(move || {
        let mut pattern = Pattern::new(PATTERN_WIDTH, PATTERN_HEIGHT, 0);
        loop {
            std::thread::sleep(PATTERN_INTERVAL);
            let Some(shared) = shared.upgrade() else { break };
            if !shared.video_on() {
                continue;
            }
            shared.outgoing_video_source.push_frame(pattern.next());
        }
    });
    if let Err(e) = spawned {
        error!("cannot start the test picture: {e}");
    }
}

/// Shows the moving test picture as the received video of the device `demux_id` (the main engine's sink) in the
/// given size, while the engine lives and until the size is set to 0 x 0.
fn show_remote_test_pattern(shared: &Arc<Shared>, demux_id: u32, width: u32, height: u32) {
    let Ok(mut pictures) = shared.remote_test_pictures.lock() else { return };
    let running = pictures.contains_key(&demux_id);
    if width == 0 || height == 0 {
        pictures.remove(&demux_id);
        return;
    }
    pictures.insert(demux_id, (width, height));
    if running {
        return;
    }
    let weak = Arc::downgrade(shared);
    let spawned = std::thread::Builder::new().name("sigmo-test-remote".into()).spawn(move || {
        let mut pattern: Option<Pattern> = None;
        loop {
            std::thread::sleep(PATTERN_INTERVAL);
            let Some(shared) = weak.upgrade() else { break };
            let size = shared.remote_test_pictures.lock().ok().and_then(|p| p.get(&demux_id).copied());
            let Some((w, h)) = size else { break };
            let p = match pattern.as_mut() {
                Some(p) if (p.w, p.h) == (w as usize, h as usize) => p,
                _ => pattern.insert(Pattern::new(w, h, demux_id as usize / 16)),
            };
            MainVideoSink.on_video_frame(demux_id, p.next());
        }
    });
    if let Err(e) = spawned {
        error!("cannot start the remote test picture: {e}");
    }
}

impl Drop for SigmoCallsEngine {
    fn drop(&mut self) {
        self.reporter.close();
        if let Err(e) = self.shared.call_manager().close() {
            error!("closing the call manager failed: {e}");
        }
        if self.shared.main {
            if let Ok(mut main) = MAIN_ENGINE.write() {
                if main.as_ref().is_some_and(|m| std::ptr::eq(m.as_ptr(), Arc::as_ptr(&self.shared))) {
                    *main = None;
                }
            }
        }
    }
}

/// # Safety
/// `engine` is null or an engine from `sigmo_calls_engine_new` that was not freed.
unsafe fn engine<'a>(engine: *mut SigmoCallsEngine) -> Option<&'a SigmoCallsEngine> {
    unsafe { engine.as_ref() }
}

/// Runs `f` with the engine; null is an invalid argument, a panic a failure.
fn with_engine(e: *mut SigmoCallsEngine, f: impl FnOnce(&SigmoCallsEngine) -> i32) -> i32 {
    guard(|| match unsafe { engine(e) } {
        Some(e) => f(e),
        None => ERR_INVALID_ARGUMENT,
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_engine_new(
    config: *const SigmoCallsEngineConfig,
    callbacks: *const SigmoCallsCallbacks,
    user_data: *mut c_void,
    engine_out: *mut *mut SigmoCallsEngine,
) -> i32 {
    guard(|| {
        init_logging();
        // SAFETY: null or valid pointers, as documented.
        let (Some(config), Some(callbacks)) = (unsafe { config.as_ref() }, unsafe { callbacks.as_ref() }) else {
            return ERR_INVALID_ARGUMENT;
        };
        if engine_out.is_null() {
            return ERR_INVALID_ARGUMENT;
        }
        match SigmoCallsEngine::new(config, *callbacks, UserData(user_data)) {
            Ok(engine) => {
                // SAFETY: checked for null above.
                unsafe { *engine_out = Box::into_raw(Box::new(engine)) };
                OK
            }
            Err(code) => code,
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_engine_free(engine: *mut SigmoCallsEngine) {
    if !engine.is_null() {
        // SAFETY: an engine of sigmo_calls_engine_new, freed once.
        let engine = unsafe { Box::from_raw(engine) };
        let _ = catch_unwind(AssertUnwindSafe(move || drop(engine)));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_set_self_uuid(engine: *mut SigmoCallsEngine, uuid: SigmoCallsBytes) -> i32 {
    with_engine(engine, |e| {
        // SAFETY: as documented.
        let uuid = unsafe { uuid.to_vec() };
        match e.shared.call_manager().set_self_uuid(uuid) {
            Ok(()) => OK,
            Err(err) => {
                error!("set_self_uuid: {err}");
                ERR_FAILED
            }
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_set_ice_servers(
    engine: *mut SigmoCallsEngine,
    servers: *const SigmoCallsIceServer,
    count: usize,
) -> i32 {
    with_engine(engine, |e| {
        if servers.is_null() && count > 0 {
            return ERR_INVALID_ARGUMENT;
        }
        let servers = if count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(servers, count) } };
        let mut list = Vec::with_capacity(count);
        for s in servers {
            // SAFETY: strings and arrays as documented.
            let (Some(username), Some(password), Some(hostname)) =
                (unsafe { str_arg(s.username) }, unsafe { str_arg(s.password) }, unsafe { str_arg(s.hostname) })
            else {
                return ERR_INVALID_ARGUMENT;
            };
            if s.urls.is_null() && s.url_count > 0 {
                return ERR_INVALID_ARGUMENT;
            }
            let urls = if s.url_count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(s.urls, s.url_count) } };
            let Some(urls) = urls.iter().map(|u| unsafe { str_arg(*u) }.map(str::to_string)).collect::<Option<Vec<_>>>()
            else {
                return ERR_INVALID_ARGUMENT;
            };
            list.push(IceServer::new(username.to_string(), password.to_string(), hostname.to_string(), urls));
        }
        if let Ok(mut ice) = e.shared.ice_servers.lock() {
            *ice = list;
        }
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_start(
    engine: *mut SigmoCallsEngine,
    peer_id: *const c_char,
    media: i32,
    local_device_id: u32,
    call_id_out: *mut u64,
) -> i32 {
    with_engine(engine, |e| {
        let (Some(peer), Some(media)) = (unsafe { str_arg(peer_id) }, media_type(media)) else {
            return ERR_INVALID_ARGUMENT;
        };
        if call_id_out.is_null() {
            return ERR_INVALID_ARGUMENT;
        }
        let call_id = CallId::random();
        e.shared.call_manager().create_outgoing_call(peer.to_string(), call_id, media, local_device_id);
        // SAFETY: checked for null.
        unsafe { *call_id_out = call_id.as_u64() };
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_proceed(
    engine: *mut SigmoCallsEngine,
    call_id: u64,
    hide_ip: bool,
    mode: i32,
    audio_levels_interval_ms: u32,
) -> i32 {
    with_engine(engine, |e| {
        let Some(mode) = data_mode(mode) else { return ERR_INVALID_ARGUMENT };
        let shared = &e.shared;
        let ice_servers = shared.ice_servers.lock().map(|s| s.clone()).unwrap_or_default();
        let local_media = LocalMedia {
            outgoing_audio_track: shared.outgoing_audio_track.clone(),
            outgoing_video_track: Some(shared.outgoing_video_track.clone()),
        };
        let ice_config = IceConfig { hide_ip, ice_servers: IceServers::new(ice_servers) };
        shared.call_manager().proceed(
            CallId::new(call_id),
            NativeCallContext,
            CallConfig::default().with_data_mode(mode),
            levels_interval(audio_levels_interval_ms),
            local_media,
            ice_config,
            shared.video_sink(),
        );
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_accept(engine: *mut SigmoCallsEngine, call_id: u64) -> i32 {
    with_engine(engine, |e| {
        e.shared.call_manager().accept_call(CallId::new(call_id));
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_drop(engine: *mut SigmoCallsEngine, call_id: u64) -> i32 {
    with_engine(engine, |e| {
        e.shared.call_manager().drop_call(CallId::new(call_id));
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_hangup(engine: *mut SigmoCallsEngine) -> i32 {
    with_engine(engine, |e| {
        e.shared.call_manager().hangup();
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_message_sent(engine: *mut SigmoCallsEngine, call_id: u64) -> i32 {
    with_engine(engine, |e| {
        e.shared.call_manager().message_sent(CallId::new(call_id));
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_message_send_failed(engine: *mut SigmoCallsEngine, call_id: u64) -> i32 {
    with_engine(engine, |e| {
        e.shared.call_manager().message_send_failure(CallId::new(call_id));
        OK
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn sigmo_calls_received_offer(
    engine: *mut SigmoCallsEngine,
    peer_id: *const c_char,
    sender_device_id: u32,
    local_device_id: u32,
    age_ms: u64,
    call_id: u64,
    media: i32,
    opaque: SigmoCallsBytes,
    sender_identity_key: SigmoCallsBytes,
    local_identity_key: SigmoCallsBytes,
) -> i32 {
    with_engine(engine, |e| {
        let (Some(peer), Some(media)) = (unsafe { str_arg(peer_id) }, media_type(media)) else {
            return ERR_INVALID_ARGUMENT;
        };
        // SAFETY: buffers as documented.
        let offer = match signaling::Offer::new(media, unsafe { opaque.to_vec() }) {
            Ok(offer) => offer,
            Err(err) => {
                warn!("received an offer that cannot be read: {err}");
                return ERR_INVALID_ARGUMENT;
            }
        };
        e.shared.call_manager().received_offer(
            peer.to_string(),
            CallId::new(call_id),
            signaling::ReceivedOffer {
                offer,
                age: Duration::from_millis(age_ms),
                sender_device_id,
                receiver_device_id: local_device_id,
                sender_identity_key: unsafe { sender_identity_key.to_vec() },
                receiver_identity_key: unsafe { local_identity_key.to_vec() },
            },
        );
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_received_answer(
    engine: *mut SigmoCallsEngine,
    peer_id: *const c_char,
    sender_device_id: u32,
    call_id: u64,
    opaque: SigmoCallsBytes,
    sender_identity_key: SigmoCallsBytes,
    local_identity_key: SigmoCallsBytes,
) -> i32 {
    with_engine(engine, |e| {
        let Some(peer) = (unsafe { str_arg(peer_id) }) else { return ERR_INVALID_ARGUMENT };
        let answer = match signaling::Answer::new(unsafe { opaque.to_vec() }) {
            Ok(answer) => answer,
            Err(err) => {
                warn!("received an answer that cannot be read: {err}");
                return ERR_INVALID_ARGUMENT;
            }
        };
        e.shared.call_manager().received_answer(
            peer.to_string(),
            CallId::new(call_id),
            signaling::ReceivedAnswer {
                answer,
                sender_device_id,
                sender_identity_key: unsafe { sender_identity_key.to_vec() },
                receiver_identity_key: unsafe { local_identity_key.to_vec() },
            },
        );
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_received_ice(
    engine: *mut SigmoCallsEngine,
    peer_id: *const c_char,
    sender_device_id: u32,
    call_id: u64,
    candidates: *const SigmoCallsBytes,
    count: usize,
) -> i32 {
    with_engine(engine, |e| {
        let Some(peer) = (unsafe { str_arg(peer_id) }) else { return ERR_INVALID_ARGUMENT };
        if candidates.is_null() && count > 0 {
            return ERR_INVALID_ARGUMENT;
        }
        let list = if count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(candidates, count) } };
        let candidates = list.iter().map(|c| signaling::IceCandidate::new(unsafe { c.to_vec() })).collect();
        e.shared.call_manager().received_ice(
            peer.to_string(),
            CallId::new(call_id),
            signaling::ReceivedIce { ice: signaling::Ice { candidates }, sender_device_id },
        );
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_received_hangup(
    engine: *mut SigmoCallsEngine,
    peer_id: *const c_char,
    sender_device_id: u32,
    call_id: u64,
    hangup_type: i32,
    hangup_device_id: u32,
) -> i32 {
    with_engine(engine, |e| {
        let Some(peer) = (unsafe { str_arg(peer_id) }) else { return ERR_INVALID_ARGUMENT };
        // Unknown types count as normal, as in RingRTC's other bindings.
        let kind = signaling::HangupType::from_i32(hangup_type).unwrap_or(signaling::HangupType::Normal);
        e.shared.call_manager().received_hangup(
            peer.to_string(),
            CallId::new(call_id),
            signaling::ReceivedHangup {
                hangup: signaling::Hangup::from_type_and_device_id(kind, hangup_device_id),
                sender_device_id,
            },
        );
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_received_busy(
    engine: *mut SigmoCallsEngine,
    peer_id: *const c_char,
    sender_device_id: u32,
    call_id: u64,
) -> i32 {
    with_engine(engine, |e| {
        let Some(peer) = (unsafe { str_arg(peer_id) }) else { return ERR_INVALID_ARGUMENT };
        e.shared.call_manager().received_busy(
            peer.to_string(),
            CallId::new(call_id),
            signaling::ReceivedBusy { sender_device_id },
        );
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_received_call_message(
    engine: *mut SigmoCallsEngine,
    sender_uuid: SigmoCallsBytes,
    sender_device_id: u32,
    local_device_id: u32,
    message: SigmoCallsBytes,
    age_ms: u64,
) -> i32 {
    with_engine(engine, |e| {
        e.shared.call_manager().received_call_message(
            unsafe { sender_uuid.to_vec() },
            sender_device_id,
            local_device_id,
            unsafe { message.to_vec() },
            Duration::from_millis(age_ms),
        );
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_set_audio_enabled(engine: *mut SigmoCallsEngine, enabled: bool) -> i32 {
    with_engine(engine, |e| {
        e.shared.outgoing_audio_track.set_enabled(enabled);
        if let Ok(mut audio) = e.shared.audio_enabled.lock() {
            *audio = enabled;
        }
        e.shared.send_sender_status();
        for client in e.shared.group_clients() {
            e.shared.call_manager().set_outgoing_audio_muted(client, !enabled);
        }
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_set_video_enabled(engine: *mut SigmoCallsEngine, enabled: bool) -> i32 {
    with_engine(engine, |e| {
        e.shared.outgoing_video_track.set_enabled(enabled);
        if let Ok(mut video) = e.shared.video_enabled.lock() {
            *video = enabled;
        }
        e.shared.send_sender_status();
        for client in e.shared.group_clients() {
            e.shared.call_manager().set_outgoing_video_muted(client, !enabled);
        }
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_set_data_mode(engine: *mut SigmoCallsEngine, mode: i32) -> i32 {
    with_engine(engine, |e| {
        let Some(mode) = data_mode(mode) else { return ERR_INVALID_ARGUMENT };
        let clients = e.shared.group_clients();
        if !clients.is_empty() {
            for client in clients {
                e.shared.call_manager().set_data_mode(client, mode);
            }
            return OK;
        }
        match e.shared.call_manager.active_connection() {
            Ok(connection) => match connection.update_data_mode(mode) {
                Ok(()) => OK,
                Err(err) => {
                    warn!("cannot change the data mode: {err}");
                    ERR_FAILED
                }
            },
            Err(_) => ERR_NO_CALL,
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_video_send_frame(
    width: u32,
    height: u32,
    format: i32,
    rotation: i32,
    data: *const u8,
    len: usize,
) -> i32 {
    guard(|| {
        let format = match format {
            0 => VideoPixelFormat::I420,
            1 => VideoPixelFormat::Nv12,
            _ => return ERR_INVALID_ARGUMENT,
        };
        let rotation = match rotation {
            0 => VideoRotation::None,
            90 => VideoRotation::Clockwise90,
            180 => VideoRotation::Clockwise180,
            270 => VideoRotation::Clockwise270,
            _ => return ERR_INVALID_ARGUMENT,
        };
        // WebRTC rotates only I420 buffers; NV12 would go out unrotated.
        if format == VideoPixelFormat::Nv12 && rotation != VideoRotation::None {
            return ERR_INVALID_ARGUMENT;
        }
        let (w, h) = (width as usize, height as usize);
        let needed = w * h + 2 * w.div_ceil(2) * h.div_ceil(2);
        if data.is_null() || width == 0 || height == 0 || width > MAX_FRAME_SIDE || height > MAX_FRAME_SIDE || len < needed {
            return ERR_INVALID_ARGUMENT;
        }
        let Some(main) = MAIN_ENGINE.read().ok().and_then(|m| m.as_ref().and_then(Weak::upgrade)) else {
            return ERR_NO_CALL;
        };
        // SAFETY: `len` readable bytes, as documented.
        let buffer = unsafe { std::slice::from_raw_parts(data, needed) };
        let frame = VideoFrame::copy_from_slice(width, height, format, buffer);
        let frame = if rotation == VideoRotation::None { frame } else { frame.rotated(rotation) };
        main.outgoing_video_source.push_frame(frame);
        OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigmo_calls_video_test_remote(
    engine: *mut SigmoCallsEngine,
    demux_id: u32,
    width: u32,
    height: u32,
) -> i32 {
    with_engine(engine, |e| {
        if !e.shared.main {
            return ERR_NO_CALL;
        }
        if width > MAX_FRAME_SIDE || height > MAX_FRAME_SIDE {
            return ERR_INVALID_ARGUMENT;
        }
        show_remote_test_pattern(&e.shared, demux_id, width, height);
        OK
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn sigmo_calls_video_set_remote_sink(f: Option<RemoteVideoFn>, user_data: *mut c_void) {
    // The write lock waits for a frame being delivered to the old sink.
    if let Ok(mut sink) = VIDEO_SINK.write() {
        *sink = f.map(|f| (f, UserData(user_data)));
    }
}

/* SPDX-License-Identifier: AGPL-3.0-or-later */
/*
 * sigmo_calls.h: C interface of libsigmo_calls.so, the calling library of Sigmo (RingRTC with Signal's WebRTC).
 *
 * Only bytes, numbers and strings cross this interface, as between Signal Desktop's JavaScript and libringrtc.node.
 * The Rust core drives the engines (signaling, call commands); the C++ side only uses the video functions at the end.
 *
 * Engines: a process may hold several engines (CallManager + PeerConnectionFactory of RingRTC each). The demo
 * counterpart is a second engine whose microphone is a sine tone. One engine can be the process's main engine:
 * camera frames go to it and its received video comes out of the video sink.
 *
 * Threads: every function may be called from any thread. Callbacks come from RingRTC's and WebRTC's threads. They
 * must copy what they need, hand it to another thread and return at once: no blocking, no calls into this library
 * from inside a callback (that can deadlock), no unwinding out of a callback. Strings and buffers passed to a
 * callback are only valid during the call. Strings are UTF-8 and NUL-terminated.
 *
 * Signaling: the library produces and consumes RingRTC's 1:1 signaling primitives (offer, answer, ICE candidates,
 * hangup, busy) whose fields map one to one onto Signal's CallMessage (SignalService.proto): media types and hangup
 * types use the protobuf numbers. After each send_signal callback the caller reports the result of sending with
 * sigmo_calls_message_sent() or sigmo_calls_message_send_failed(); RingRTC sends the next message only then.
 *
 * Identity keys: the public identity keys of the remote and the local account, serialized without the leading key
 * type byte (32 bytes for Curve25519), as Signal Desktop passes them.
 */
#ifndef SIGMO_CALLS_H
#define SIGMO_CALLS_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Version of this interface; sigmo_calls_api_version() of the loaded library must return the same number. */
#define SIGMO_CALLS_API_VERSION 2

/* Results of the functions returning int32_t. */
#define SIGMO_CALLS_OK 0
#define SIGMO_CALLS_ERR_INVALID_ARGUMENT 1 /* null pointer, bad UTF-8, unknown enum value */
#define SIGMO_CALLS_ERR_NO_CALL 2          /* no active call (or not this one) where one is needed */
#define SIGMO_CALLS_ERR_UNIMPLEMENTED 3
#define SIGMO_CALLS_ERR_FAILED 4 /* the library could not do it; details are logged */

/* Media type of a call (CallMessage.Offer.Type). */
#define SIGMO_CALLS_MEDIA_AUDIO 0
#define SIGMO_CALLS_MEDIA_VIDEO 1

/* Hangup types (CallMessage.Hangup.Type). */
#define SIGMO_CALLS_HANGUP_NORMAL 0
#define SIGMO_CALLS_HANGUP_ACCEPTED 1 /* accepted on another device of the callee */
#define SIGMO_CALLS_HANGUP_DECLINED 2 /* declined on another device of the callee */
#define SIGMO_CALLS_HANGUP_BUSY 3     /* busy on another device of the callee */
#define SIGMO_CALLS_HANGUP_NEED_PERMISSION 4

/* Kinds of signaling messages to send. */
#define SIGMO_CALLS_SIGNAL_OFFER 0
#define SIGMO_CALLS_SIGNAL_ANSWER 1
#define SIGMO_CALLS_SIGNAL_ICE 2
#define SIGMO_CALLS_SIGNAL_HANGUP 3
#define SIGMO_CALLS_SIGNAL_BUSY 4

/* Call states (call_state callback). */
#define SIGMO_CALLS_STATE_INCOMING 0     /* detail: media type. Answer with sigmo_calls_proceed() or _drop() */
#define SIGMO_CALLS_STATE_OUTGOING 1     /* detail: media type. Continue with sigmo_calls_proceed() */
#define SIGMO_CALLS_STATE_RINGING 2      /* incoming: it rings here; outgoing: it rings at the callee */
#define SIGMO_CALLS_STATE_CONNECTED 3    /* accepted and media connected, also after reconnecting */
#define SIGMO_CALLS_STATE_RECONNECTING 4 /* the connection was lost, ICE is trying again */
#define SIGMO_CALLS_STATE_ENDED 5        /* detail: SIGMO_CALLS_END_* */
#define SIGMO_CALLS_STATE_REJECTED 6     /* an incoming offer was not taken up; detail: SIGMO_CALLS_REJECT_* */
#define SIGMO_CALLS_STATE_CONCLUDED 7    /* nothing more comes for this call id */

/* Why a call ended (detail of SIGMO_CALLS_STATE_ENDED). */
#define SIGMO_CALLS_END_LOCAL_HANGUP 0
#define SIGMO_CALLS_END_REMOTE_HANGUP 1           /* before connecting: the callee declined */
#define SIGMO_CALLS_END_REMOTE_NEED_PERMISSION 2  /* the remote has not accepted us (message request, blocked) */
#define SIGMO_CALLS_END_ACCEPTED_ELSEWHERE 3      /* another device of ours accepted */
#define SIGMO_CALLS_END_DECLINED_ELSEWHERE 4      /* another device of ours declined */
#define SIGMO_CALLS_END_BUSY_ELSEWHERE 5          /* another device of ours was busy */
#define SIGMO_CALLS_END_REMOTE_BUSY 6             /* the callee is in another call */
#define SIGMO_CALLS_END_GLARE 7                   /* both called each other at the same time */
#define SIGMO_CALLS_END_RECALL 8                  /* the remote called again during the call */
#define SIGMO_CALLS_END_TIMEOUT 9                 /* nobody accepted, or setup took too long */
#define SIGMO_CALLS_END_INTERNAL_FAILURE 10
#define SIGMO_CALLS_END_SIGNALING_FAILURE 11      /* a signaling message could not be sent */
#define SIGMO_CALLS_END_CONNECTION_FAILURE 12     /* media could not connect or the connection broke */
#define SIGMO_CALLS_END_DROPPED 13                /* sigmo_calls_drop() */
#define SIGMO_CALLS_END_OTHER 14

/* Why an incoming offer was rejected (detail of SIGMO_CALLS_STATE_REJECTED). */
#define SIGMO_CALLS_REJECT_GLARE_FAILURE 0
#define SIGMO_CALLS_REJECT_OFFER_EXPIRED 1   /* too old when it arrived: a missed call */
#define SIGMO_CALLS_REJECT_WHILE_ACTIVE 2    /* another call is active; busy was sent to the caller */
#define SIGMO_CALLS_REJECT_OFFER_WITH_GLARE 3

/* Remote media (remote_media callback). */
#define SIGMO_CALLS_REMOTE_AUDIO 0 /* enabled = the remote is not muted */
#define SIGMO_CALLS_REMOTE_VIDEO 1 /* enabled = the remote sends video */
#define SIGMO_CALLS_REMOTE_SCREEN 2 /* enabled = the remote shares its screen */

/* Local network adapter of the media connection (network_route callback). */
#define SIGMO_CALLS_ADAPTER_UNKNOWN 0
#define SIGMO_CALLS_ADAPTER_ETHERNET 1
#define SIGMO_CALLS_ADAPTER_WIFI 2
#define SIGMO_CALLS_ADAPTER_CELLULAR 3
#define SIGMO_CALLS_ADAPTER_VPN 4
#define SIGMO_CALLS_ADAPTER_LOOPBACK 5

/* Data mode (bit rate). */
#define SIGMO_CALLS_DATA_MODE_LOW 0    /* mobile data, battery saving */
#define SIGMO_CALLS_DATA_MODE_NORMAL 1

/* Audio of an engine. */
#define SIGMO_CALLS_AUDIO_DEVICES 0 /* PulseAudio API (PipeWire), default devices, streams with media.role "phone" */
#define SIGMO_CALLS_AUDIO_TONE 1    /* no audio device: the microphone is a sine tone, received audio is discarded */

/* Camera of an engine: what it sends while its video is enabled. */
#define SIGMO_CALLS_CAMERA_FRAMES 0  /* frames of sigmo_calls_video_send_frame() (main engine), else nothing */
#define SIGMO_CALLS_CAMERA_PATTERN 1 /* a moving test picture made by the library (tests, demo counterpart) */

/* Video frame formats. Planes are packed without padding: I420 is Y (w*h), U and V ((w+1)/2 * (h+1)/2 each);
 * NV12 is Y (w*h) followed by interleaved UV ((w+1)/2 * (h+1)/2 pairs). */
#define SIGMO_CALLS_VIDEO_I420 0
#define SIGMO_CALLS_VIDEO_NV12 1

/* Log levels (as Rust's log crate). */
#define SIGMO_CALLS_LOG_ERROR 1
#define SIGMO_CALLS_LOG_WARN 2
#define SIGMO_CALLS_LOG_INFO 3
#define SIGMO_CALLS_LOG_DEBUG 4
#define SIGMO_CALLS_LOG_TRACE 5

typedef struct SigmoCallsEngine SigmoCallsEngine;

typedef struct SigmoCallsBytes {
    const uint8_t *data; /* may be NULL when len is 0 */
    size_t len;
} SigmoCallsBytes;

/* A signaling message to send to peer_id. */
typedef struct SigmoCallsSignal {
    int32_t kind;          /* SIGMO_CALLS_SIGNAL_* */
    const char *peer_id;   /* the peer id given when the call started or the offer arrived */
    uint64_t call_id;
    uint32_t device_id;    /* destination device, 0 = all devices of peer_id (CallMessage.destinationDeviceId) */
    int32_t media_type;    /* OFFER: SIGMO_CALLS_MEDIA_* */
    SigmoCallsBytes opaque; /* OFFER, ANSWER: the opaque field */
    const SigmoCallsBytes *candidates; /* ICE: the opaque fields of the candidates */
    size_t candidate_count;
    int32_t hangup_type;      /* HANGUP: SIGMO_CALLS_HANGUP_* */
    uint32_t hangup_device_id; /* HANGUP: device id of the hangup, 0 = none */
} SigmoCallsSignal;

/* Callbacks of an engine; each may be NULL. See the notes on threads above. */
typedef struct SigmoCallsCallbacks {
    /* Send a signaling message; report the result with sigmo_calls_message_sent()/_send_failed(). Offers and
     * hangups are urgent, the others not. */
    void (*send_signal)(void *user_data, const SigmoCallsSignal *signal);
    /* Send an opaque call message (CallMessage.opaque) to one account, for group calls; urgency 0 = normal,
     * 1 = handle immediately. */
    void (*send_call_message)(void *user_data, SigmoCallsBytes recipient_uuid, SigmoCallsBytes message,
                              int32_t urgency);
    /* The state of the call with peer_id changed; detail as noted at SIGMO_CALLS_STATE_*. */
    void (*call_state)(void *user_data, const char *peer_id, uint64_t call_id, int32_t state, int32_t detail);
    /* The remote enabled or disabled its audio, video or screen sharing (SIGMO_CALLS_REMOTE_*). */
    void (*remote_media)(void *user_data, const char *peer_id, int32_t kind, bool enabled);
    /* The media path changed: local adapter (SIGMO_CALLS_ADAPTER_*) and whether a TURN relay is in the path. */
    void (*network_route)(void *user_data, const char *peer_id, int32_t adapter, bool local_relayed,
                          bool remote_relayed);
    /* Audio levels (0 to 32767) of the microphone and of the received audio, at the interval given to proceed. */
    void (*audio_levels)(void *user_data, const char *peer_id, uint16_t captured, uint16_t received);
    /* The bandwidth is too low for video (recovered = false) or good again (true). */
    void (*low_bandwidth_for_video)(void *user_data, const char *peer_id, bool recovered);
} SigmoCallsCallbacks;

typedef struct SigmoCallsEngineConfig {
    int32_t audio;            /* SIGMO_CALLS_AUDIO_* */
    uint32_t tone_hz;         /* SIGMO_CALLS_AUDIO_TONE: frequency of the microphone tone, 0 = silence */
    int32_t camera;           /* SIGMO_CALLS_CAMERA_* */
    bool main;                /* the process's main engine (video functions below); at most one at a time */
    const char *field_trials; /* WebRTC field trials, NULL or "" for none */
} SigmoCallsEngineConfig;

/* A TURN/STUN server for sigmo_calls_set_ice_servers(). */
typedef struct SigmoCallsIceServer {
    const char *username;
    const char *password;
    const char *hostname; /* host name for TLS when the urls contain IP addresses, may be "" */
    const char *const *urls;
    size_t url_count;
} SigmoCallsIceServer;

/* SIGMO_CALLS_API_VERSION of the library. */
uint32_t sigmo_calls_api_version(void);

/* Log lines of RingRTC and WebRTC go to fn (from any thread, same rules as callbacks), up to max_level.
 * fn NULL turns logging off. Global for the process. */
void sigmo_calls_set_logger(void (*fn)(void *user_data, int32_t level, const char *target, const char *message),
                            void *user_data, int32_t max_level);

/* Creates an engine. callbacks is copied; user_data is passed to every callback until sigmo_calls_engine_free()
 * returns. */
int32_t sigmo_calls_engine_new(const SigmoCallsEngineConfig *config, const SigmoCallsCallbacks *callbacks,
                               void *user_data, SigmoCallsEngine **engine_out);
/* Ends any call of the engine and frees it. No callback runs after it returned. Not from inside a callback. */
void sigmo_calls_engine_free(SigmoCallsEngine *engine);

/* The own account's ACI as 16 bytes (needed for group calls later). */
int32_t sigmo_calls_set_self_uuid(SigmoCallsEngine *engine, SigmoCallsBytes uuid);
/* TURN servers for the calls proceeding from now on (they are short-lived: set them before each proceed). */
int32_t sigmo_calls_set_ice_servers(SigmoCallsEngine *engine, const SigmoCallsIceServer *servers, size_t count);

/* Starts an outgoing call to peer_id (any string naming the remote account, e.g. its ACI). The call id is written
 * to call_id_out; the call reports SIGMO_CALLS_STATE_OUTGOING, then the caller calls sigmo_calls_proceed(). */
int32_t sigmo_calls_start(SigmoCallsEngine *engine, const char *peer_id, int32_t media_type,
                          uint32_t local_device_id, uint64_t *call_id_out);
/* Continues a call after SIGMO_CALLS_STATE_OUTGOING or _INCOMING with the ICE servers set before. hide_ip: only
 * relayed connections (the IP address stays hidden from the remote). audio_levels_interval_ms: 0 = no levels,
 * else at least 200 (RingRTC's tick, in whose steps the levels come). */
int32_t sigmo_calls_proceed(SigmoCallsEngine *engine, uint64_t call_id, bool hide_ip, int32_t data_mode,
                            uint32_t audio_levels_interval_ms);
/* Accepts the ringing incoming call. */
int32_t sigmo_calls_accept(SigmoCallsEngine *engine, uint64_t call_id);
/* Drops the call without telling the remote (e.g. after sending a need-permission hangup oneself). */
int32_t sigmo_calls_drop(SigmoCallsEngine *engine, uint64_t call_id);
/* Hangs up the active call; while an incoming call rings this declines it. */
int32_t sigmo_calls_hangup(SigmoCallsEngine *engine);

/* Result of sending the last signaling message of call_id. */
int32_t sigmo_calls_message_sent(SigmoCallsEngine *engine, uint64_t call_id);
int32_t sigmo_calls_message_send_failed(SigmoCallsEngine *engine, uint64_t call_id);

/* Received signaling. peer_id names the sender as for sigmo_calls_start(); sender_device_id is the sending
 * device. age_ms: time since the message was sent (envelope timestamp); RingRTC rejects too old offers. */
int32_t sigmo_calls_received_offer(SigmoCallsEngine *engine, const char *peer_id, uint32_t sender_device_id,
                                   uint32_t local_device_id, uint64_t age_ms, uint64_t call_id, int32_t media_type,
                                   SigmoCallsBytes opaque, SigmoCallsBytes sender_identity_key,
                                   SigmoCallsBytes local_identity_key);
int32_t sigmo_calls_received_answer(SigmoCallsEngine *engine, const char *peer_id, uint32_t sender_device_id,
                                    uint64_t call_id, SigmoCallsBytes opaque, SigmoCallsBytes sender_identity_key,
                                    SigmoCallsBytes local_identity_key);
int32_t sigmo_calls_received_ice(SigmoCallsEngine *engine, const char *peer_id, uint32_t sender_device_id,
                                 uint64_t call_id, const SigmoCallsBytes *candidates, size_t candidate_count);
int32_t sigmo_calls_received_hangup(SigmoCallsEngine *engine, const char *peer_id, uint32_t sender_device_id,
                                    uint64_t call_id, int32_t hangup_type, uint32_t hangup_device_id);
int32_t sigmo_calls_received_busy(SigmoCallsEngine *engine, const char *peer_id, uint32_t sender_device_id,
                                  uint64_t call_id);
/* CallMessage.opaque (group calls); sender_uuid is the sender's ACI as 16 bytes. */
int32_t sigmo_calls_received_call_message(SigmoCallsEngine *engine, SigmoCallsBytes sender_uuid,
                                          uint32_t sender_device_id, uint32_t local_device_id,
                                          SigmoCallsBytes message, uint64_t age_ms);

/* Microphone on/off (mute) and camera on/off; also tells the remote. May be called before the call connects. */
int32_t sigmo_calls_set_audio_enabled(SigmoCallsEngine *engine, bool enabled);
int32_t sigmo_calls_set_video_enabled(SigmoCallsEngine *engine, bool enabled);
/* SIGMO_CALLS_DATA_MODE_* for the active call. */
int32_t sigmo_calls_set_data_mode(SigmoCallsEngine *engine, int32_t data_mode);

/* Video of the main engine, for the C++ side. */

/* A camera frame (SIGMO_CALLS_VIDEO_*, packed as described there) rotated by rotation degrees clockwise (0, 90,
 * 180, 270) to show upright. Copied; dropped (SIGMO_CALLS_ERR_NO_CALL) without a main engine. */
int32_t sigmo_calls_video_send_frame(uint32_t width, uint32_t height, int32_t format, int32_t rotation,
                                     const uint8_t *data, size_t len);
/* Each frame received by the main engine, upright, as packed I420 (len = w*h + 2 * ((w+1)/2 * (h+1)/2)), from a
 * decoder thread: copy it and return. fn NULL removes the sink; returns after a running call of the old one ended. */
void sigmo_calls_video_set_sink(void (*fn)(void *user_data, uint32_t width, uint32_t height, const uint8_t *i420,
                                           size_t len),
                                void *user_data);

#ifdef __cplusplus
}
#endif

#endif /* SIGMO_CALLS_H */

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
 *
 * Group calls (section "Group calls" below) go through Signal's SFU. As with Signal Desktop, the caller makes the
 * HTTP requests of the SFU client (http_request callback, sigmo_calls_http_response()), gives the membership proof
 * (the group call token of the group server) and the member list when asked, and sends the opaque call messages
 * (rings, media keys) to members. UUIDs (ACIs) are 16 bytes, group ids 32 bytes.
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
#define SIGMO_CALLS_API_VERSION 4

/* Results of the functions returning int32_t. */
#define SIGMO_CALLS_OK 0
#define SIGMO_CALLS_ERR_INVALID_ARGUMENT 1 /* null pointer, bad UTF-8, unknown enum value */
#define SIGMO_CALLS_ERR_NO_CALL 2          /* no active call (or not this one) where one is needed */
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

/* Group calls: connection state of a client (group_connection_state callback). */
#define SIGMO_CALLS_GROUP_NOT_CONNECTED 0
#define SIGMO_CALLS_GROUP_CONNECTING 1
#define SIGMO_CALLS_GROUP_CONNECTED 2
#define SIGMO_CALLS_GROUP_RECONNECTING 3

/* Group calls: join state of a client (group_join_state callback); PENDING and JOINED come with the own demux id. */
#define SIGMO_CALLS_GROUP_NOT_JOINED 0
#define SIGMO_CALLS_GROUP_JOINING 1
#define SIGMO_CALLS_GROUP_PENDING 2 /* waiting for an admin (call links) */
#define SIGMO_CALLS_GROUP_JOINED 3

/* Why a group call ended (group_ended callback). */
#define SIGMO_CALLS_GROUP_END_LEFT 0              /* sigmo_calls_group_disconnect() */
#define SIGMO_CALLS_GROUP_END_SERVER 1            /* the SFU ended it */
#define SIGMO_CALLS_GROUP_END_DENIED 2            /* an admin denied joining (call links) */
#define SIGMO_CALLS_GROUP_END_REMOVED 3           /* an admin removed this device */
#define SIGMO_CALLS_GROUP_END_BUSY 4              /* another call is active */
#define SIGMO_CALLS_GROUP_END_FULL 5              /* the call has the most devices it may have */
#define SIGMO_CALLS_GROUP_END_CONNECTION_FAILED 6 /* ICE failed while connecting or after */
#define SIGMO_CALLS_GROUP_END_JOIN_FAILED 7       /* the SFU did not let this device join */
#define SIGMO_CALLS_GROUP_END_OTHER 8

/* What happened to a group ring (group_ring callback; RingRTC's RingUpdate). */
#define SIGMO_CALLS_RING_REQUESTED 0           /* sender rings this account */
#define SIGMO_CALLS_RING_EXPIRED 1             /* it rang too long ago */
#define SIGMO_CALLS_RING_ACCEPTED_ELSEWHERE 2  /* another device of ours joined */
#define SIGMO_CALLS_RING_DECLINED_ELSEWHERE 3
#define SIGMO_CALLS_RING_BUSY_LOCALLY 4        /* this device was in another call; the library answered busy */
#define SIGMO_CALLS_RING_BUSY_ELSEWHERE 5
#define SIGMO_CALLS_RING_CANCELLED 6           /* the sender ended the ring */

/* Why this device ends a ring (sigmo_calls_cancel_group_ring()). */
#define SIGMO_CALLS_RING_CANCEL_SILENT (-1) /* nothing goes to the other devices */
#define SIGMO_CALLS_RING_CANCEL_DECLINED 0
#define SIGMO_CALLS_RING_CANCEL_BUSY 1

/* HTTP methods (http_request callback). */
#define SIGMO_CALLS_HTTP_GET 0
#define SIGMO_CALLS_HTTP_PUT 1
#define SIGMO_CALLS_HTTP_POST 2
#define SIGMO_CALLS_HTTP_DELETE 3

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

typedef struct SigmoCallsHttpHeader {
    const char *name;
    const char *value;
} SigmoCallsHttpHeader;

/* An HTTP request of the SFU client; answer it with sigmo_calls_http_response(). */
typedef struct SigmoCallsHttpRequest {
    int32_t method; /* SIGMO_CALLS_HTTP_* */
    const char *url;
    const SigmoCallsHttpHeader *headers;
    size_t header_count;
    bool has_body;
    SigmoCallsBytes body;
} SigmoCallsHttpRequest;

/* A member of a group: ACI and the ACI encrypted with the group's secret parameters (as in the group state). */
typedef struct SigmoCallsGroupMember {
    SigmoCallsBytes user_id;
    SigmoCallsBytes member_id;
} SigmoCallsGroupMember;

typedef struct SigmoCallsPeekDevice {
    uint32_t demux_id;
    SigmoCallsBytes user_id; /* empty when the SFU's id matches no member */
} SigmoCallsPeekDevice;

/* Who is in a group call. */
typedef struct SigmoCallsPeekInfo {
    const SigmoCallsPeekDevice *devices;
    size_t device_count;
    size_t pending_count;   /* devices waiting to be let in (call links) */
    SigmoCallsBytes creator; /* empty when unknown */
    const char *era_id;     /* the call's era, NULL when no call runs */
    uint32_t max_devices;   /* 0 = unknown */
} SigmoCallsPeekInfo;

/* Another device in a joined group call. Tri-state fields: -1 unknown (no heartbeat yet), 0 no, 1 yes. */
typedef struct SigmoCallsRemoteDevice {
    uint32_t demux_id;
    SigmoCallsBytes user_id;
    bool media_keys_received;
    int8_t audio_muted;
    int8_t video_muted;
    int8_t presenting;
    int8_t sharing_screen;
    uint64_t added_time_ms;   /* when it joined (ms since the epoch) */
    uint64_t speaker_time_ms; /* when it last became the main speaker, 0 = never */
} SigmoCallsRemoteDevice;

typedef struct SigmoCallsAudioLevel {
    uint32_t demux_id;
    uint16_t level; /* 0 to 32767 */
} SigmoCallsAudioLevel;

/* The size in which a device of a group call is shown (0 x 0: not shown). */
typedef struct SigmoCallsVideoRequest {
    uint32_t demux_id;
    uint16_t width;
    uint16_t height;
} SigmoCallsVideoRequest;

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

    /* Group calls. client is the id of sigmo_calls_group_create(). */

    /* Send an opaque call message to the members of group_id (rings), or only to the recipients (ACIs) when
     * recipient_count is not 0; urgency as for send_call_message. */
    void (*send_call_message_to_group)(void *user_data, SigmoCallsBytes group_id, SigmoCallsBytes message,
                                       int32_t urgency, const SigmoCallsBytes *recipients, size_t recipient_count);
    /* Make an HTTP request (to the SFU) and answer with sigmo_calls_http_response(). */
    void (*http_request)(void *user_data, uint32_t request_id, const SigmoCallsHttpRequest *request);
    /* The client needs the membership proof (sigmo_calls_group_set_membership_proof()) or the member list
     * (sigmo_calls_group_set_members()). */
    void (*group_request_membership_proof)(void *user_data, uint32_t client);
    void (*group_request_members)(void *user_data, uint32_t client);
    /* SIGMO_CALLS_GROUP_NOT_CONNECTED etc. */
    void (*group_connection_state)(void *user_data, uint32_t client, int32_t state);
    /* SIGMO_CALLS_GROUP_NOT_JOINED etc.; demux_id is this device's in the call (PENDING, JOINED), else 0. */
    void (*group_join_state)(void *user_data, uint32_t client, int32_t state, uint32_t demux_id);
    /* All other devices in the call, after every change. */
    void (*group_remote_devices)(void *user_data, uint32_t client, const SigmoCallsRemoteDevice *devices,
                                 size_t count);
    /* Who is in the call, after every change, while connected. */
    void (*group_peek_changed)(void *user_data, uint32_t client, const SigmoCallsPeekInfo *peek);
    /* Answer of sigmo_calls_group_peek(): status 200 with the peek (no call: no devices), else the HTTP status of
     * the failure (or 6xx/7xx when the request failed or the answer was unreadable) and NULL. */
    void (*peek_result)(void *user_data, uint32_t request_id, uint16_t status, const SigmoCallsPeekInfo *peek);
    /* The call ended for this client (SIGMO_CALLS_GROUP_END_*); delete the client then. */
    void (*group_ended)(void *user_data, uint32_t client, int32_t reason);
    /* A ring of sender in group_id changed (SIGMO_CALLS_RING_*). */
    void (*group_ring)(void *user_data, SigmoCallsBytes group_id, int64_t ring_id, SigmoCallsBytes sender,
                       int32_t update);
    /* Audio levels of the microphone and of the other devices, at the interval given to sigmo_calls_group_create(). */
    void (*group_audio_levels)(void *user_data, uint32_t client, uint16_t captured, const SigmoCallsAudioLevel *levels,
                               size_t count);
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
/* Ends any call of the engine (without telling the remote: hang up and let the hangup go out first) and frees it.
 * No callback runs after it returned. Not from inside a callback. */
void sigmo_calls_engine_free(SigmoCallsEngine *engine);

/* The own account's ACI as 16 bytes (group calls; ring answers count only from the own account). */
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

/* Microphone on/off (mute) and camera on/off; also tells the remote (1:1 and group calls). May be called before the
 * call connects; a new group call starts with the state set here. */
int32_t sigmo_calls_set_audio_enabled(SigmoCallsEngine *engine, bool enabled);
int32_t sigmo_calls_set_video_enabled(SigmoCallsEngine *engine, bool enabled);
/* SIGMO_CALLS_DATA_MODE_* for the active call (1:1 or group). */
int32_t sigmo_calls_set_data_mode(SigmoCallsEngine *engine, int32_t data_mode);

/* Group calls. */

/* The answer to an http_request: status 0 = the request failed (no answer). */
int32_t sigmo_calls_http_response(SigmoCallsEngine *engine, uint32_t request_id, uint16_t status, SigmoCallsBytes body);
/* Asks the SFU at sfu_url who is in the call of the group whose membership_proof is given; the answer comes as
 * peek_result with request_id (chosen by the caller). Needs no group call client. */
int32_t sigmo_calls_group_peek(SigmoCallsEngine *engine, uint32_t request_id, const char *sfu_url,
                               SigmoCallsBytes membership_proof, const SigmoCallsGroupMember *members,
                               size_t member_count);
/* Creates the client of the call of group_id (32 bytes) at sfu_url; audio_levels_interval_ms as for proceed. Received
 * video of the main engine goes to the remote sink with the senders' demux ids. */
int32_t sigmo_calls_group_create(SigmoCallsEngine *engine, SigmoCallsBytes group_id, const char *sfu_url,
                                 uint32_t audio_levels_interval_ms, uint32_t *client_out);
/* Connects to the SFU (asks for proof and members), joins the call, leaves it (group_ended follows) and deletes the
 * client after group_ended. */
int32_t sigmo_calls_group_connect(SigmoCallsEngine *engine, uint32_t client);
int32_t sigmo_calls_group_join(SigmoCallsEngine *engine, uint32_t client);
int32_t sigmo_calls_group_disconnect(SigmoCallsEngine *engine, uint32_t client);
int32_t sigmo_calls_group_delete(SigmoCallsEngine *engine, uint32_t client);
/* Lets the call ring at all other members; only when this device starts the call (else the library ignores it). */
int32_t sigmo_calls_group_ring(SigmoCallsEngine *engine, uint32_t client);
int32_t sigmo_calls_group_set_membership_proof(SigmoCallsEngine *engine, uint32_t client, SigmoCallsBytes proof);
int32_t sigmo_calls_group_set_members(SigmoCallsEngine *engine, uint32_t client, const SigmoCallsGroupMember *members,
                                      size_t count);
/* The sizes in which the devices are shown; the SFU sends video to match. */
int32_t sigmo_calls_group_request_video(SigmoCallsEngine *engine, uint32_t client,
                                        const SigmoCallsVideoRequest *requests, size_t count,
                                        uint16_t active_speaker_height);
/* Ends a ring here (SIGMO_CALLS_RING_CANCEL_*); declined and busy go to our other devices. */
int32_t sigmo_calls_cancel_group_ring(SigmoCallsEngine *engine, SigmoCallsBytes group_id, int64_t ring_id,
                                      int32_t reason);

/* Video of the main engine, for the C++ side. */

/* A camera frame (SIGMO_CALLS_VIDEO_*, packed as described there, at most 8192 x 8192) rotated by rotation degrees
 * clockwise (0, 90, 180, 270) to show upright; NV12 only with rotation 0. Copied; dropped (SIGMO_CALLS_ERR_NO_CALL)
 * without a main engine. */
int32_t sigmo_calls_video_send_frame(uint32_t width, uint32_t height, int32_t format, int32_t rotation,
                                     const uint8_t *data, size_t len);
/* Each frame received by the main engine, upright, as packed I420 (len = w*h + 2 * ((w+1)/2 * (h+1)/2)), with the
 * demux id of the sending device of a group call (any number in 1:1 calls), from a decoder thread: copy it and
 * return. fn NULL removes the sink; returns after a running call of the old one ended. */
void sigmo_calls_video_set_remote_sink(void (*fn)(void *user_data, uint32_t demux_id, uint32_t width, uint32_t height,
                                                  const uint8_t *i420, size_t len),
                                       void *user_data);
/* Demo and tests (group calls without an SFU): the main engine's sink gets a moving test picture of width x height
 * (at most 8192 x 8192) as the video of the device demux_id, about 15 frames a second, until 0 x 0 or the engine is
 * freed. */
int32_t sigmo_calls_video_test_remote(SigmoCallsEngine *engine, uint32_t demux_id, uint32_t width, uint32_t height);

#ifdef __cplusplus
}
#endif

#endif /* SIGMO_CALLS_H */

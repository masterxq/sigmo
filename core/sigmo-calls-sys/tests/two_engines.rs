// SPDX-License-Identifier: AGPL-3.0-or-later
//! Two engines in one process call each other with tones instead of audio devices; the test passes when both are
//! connected and hear the other side. Needs the library: CMake runs it as ctest `sigmo_calls_two_engines` with
//! SIGMO_CALLS_LIBRARY set; without that variable it is skipped.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use sigmo_calls_sys::*;

const A: &str = "peer-a";
const B: &str = "peer-b";

#[test]
fn audio_call_between_two_engines() {
    if std::env::var_os("SIGMO_CALLS_LIBRARY").is_none() {
        eprintln!("SIGMO_CALLS_LIBRARY is not set, skipped");
        return;
    }
    set_logger(
        |level, target, message| eprintln!("{level:?} {target}: {message}"),
        if std::env::var_os("SIGMO_CALLS_DEBUG").is_some() { LogLevel::Debug } else { LogLevel::Warn },
    )
    .expect("library loads");

    let (tx, rx) = mpsc::channel::<(&'static str, Event)>();
    let engine = |name: &'static str, hz| {
        let tx = tx.clone();
        let config =
            EngineConfig { audio: Audio::Tone { hz }, camera: Camera::Frames, main: false, field_trials: String::new() };
        Engine::new(&config, move |event| {
            let _ = tx.send((name, event));
        })
        .expect("engine")
    };
    let a = engine(A, 440);
    let b = engine(B, 660);
    // Identity keys only feed the key derivation; each side must see the same pair.
    let (key_a, key_b) = ([0xaa_u8; 32], [0xbb_u8; 32]);

    let call_id = a.start(B, Media::Audio, 1).expect("start");
    let deadline = Instant::now() + Duration::from_secs(30);
    let (mut connected_a, mut connected_b) = (false, false);
    let (mut heard_a, mut heard_b) = (0u16, 0u16);
    let mut hung_up = false;
    let (mut ended_a, mut ended_b) = (false, false);

    while !(ended_a && ended_b) {
        let left = deadline.checked_duration_since(Instant::now()).expect("timed out");
        let (who, event) = rx.recv_timeout(left).expect("timed out waiting for events");
        let (me, other, my_key, other_key) = if who == A { (&a, &b, key_a, key_b) } else { (&b, &a, key_b, key_a) };
        let me_name = who;
        match event {
            Event::Send { call_id, signal, .. } => {
                match signal {
                    Signal::Offer { media, opaque } => other
                        .received_offer(&ReceivedOffer {
                            peer: me_name,
                            sender_device_id: 1,
                            local_device_id: 1,
                            age: Duration::ZERO,
                            call_id,
                            media,
                            opaque: &opaque,
                            sender_identity_key: &my_key,
                            local_identity_key: &other_key,
                        })
                        .expect("offer"),
                    Signal::Answer { opaque } => other
                        .received_answer(&ReceivedAnswer {
                            peer: me_name,
                            sender_device_id: 1,
                            call_id,
                            opaque: &opaque,
                            sender_identity_key: &my_key,
                            local_identity_key: &other_key,
                        })
                        .expect("answer"),
                    Signal::Ice { candidates } => other.received_ice(me_name, 1, call_id, &candidates).expect("ice"),
                    Signal::Hangup { kind, device_id } => {
                        other.received_hangup(me_name, 1, call_id, kind, device_id).expect("hangup")
                    }
                    Signal::Busy => other.received_busy(me_name, 1, call_id).expect("busy"),
                }
                me.message_sent(call_id).expect("message_sent");
            }
            Event::State { call_id: id, state, .. } => {
                eprintln!("{who}: {state:?}");
                assert_eq!(id, call_id);
                match state {
                    CallState::Outgoing(Media::Audio) | CallState::Incoming(Media::Audio) => {
                        me.proceed(id, false, DataMode::Normal, Some(Duration::from_millis(200))).expect("proceed")
                    }
                    CallState::Ringing if who == B => me.accept(id).expect("accept"),
                    CallState::Connected if who == A => connected_a = true,
                    CallState::Connected => connected_b = true,
                    CallState::Ended(reason) => {
                        assert!(hung_up, "{who} ended before the hangup: {reason:?}");
                        if who == A {
                            ended_a = true;
                        } else {
                            ended_b = true;
                        }
                    }
                    _ => {}
                }
            }
            Event::AudioLevels { captured, received, .. } => {
                if who == A {
                    heard_a = heard_a.max(received);
                } else {
                    heard_b = heard_b.max(received);
                }
                if !hung_up && connected_a && connected_b && heard_a > 0 && heard_b > 0 {
                    eprintln!("connected, levels heard: {A} {heard_a}, {B} {heard_b} (last captured {captured})");
                    hung_up = true;
                    a.hangup().expect("hangup");
                }
            }
            _ => {}
        }
    }
    assert!(connected_a && connected_b && heard_a > 0 && heard_b > 0);
}

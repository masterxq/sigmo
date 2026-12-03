// SPDX-License-Identifier: AGPL-3.0-or-later
//! `CallMessage` (Signal protocol) <-> the signaling primitives of RingRTC.
//!
//! The mapping follows Whisperfish (`whisperfish/src/worker/client/call.rs` and `call/call_manager.rs`,
//! https://gitlab.com/whisperfish/whisperfish, AGPL-3.0-only): one call message can carry several parts; a
//! part without call id or without its opaque RingRTC data is dropped; hangups of type accepted, declined and
//! busy need the device id of the other device, `NeedPermission` may come without one.

use presage::libsignal_service::proto::call_message::{self, hangup, offer, Answer, Busy, Hangup, IceUpdate, Offer};
use presage::libsignal_service::proto::CallMessage;

/// How a call was ended by the other side, as RingRTC tells it (`signaling::HangupType`). The device is the one
/// of the callee's account that accepted, declined or was busy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HangupKind {
    Normal,
    AcceptedOnAnotherDevice(u32),
    DeclinedOnAnotherDevice(u32),
    BusyOnAnotherDevice(u32),
    NeedPermission(Option<u32>),
}

/// One signaling message of a 1:1 call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    Offer { video: bool, opaque: Vec<u8> },
    Answer { opaque: Vec<u8> },
    /// ICE candidates (opaque RingRTC data each).
    Ice { candidates: Vec<Vec<u8>> },
    Hangup(HangupKind),
    Busy,
}

impl Signal {
    /// Name for the log (never the content).
    pub fn name(&self) -> &'static str {
        match self {
            Signal::Offer { .. } => "offer",
            Signal::Answer { .. } => "answer",
            Signal::Ice { .. } => "ice",
            Signal::Hangup(_) => "hangup",
            Signal::Busy => "busy",
        }
    }

    /// Offers and hangups have to reach a sleeping phone at once; Signal sends the rest as not urgent.
    pub fn urgent(&self) -> bool {
        matches!(self, Signal::Offer { .. } | Signal::Hangup(_))
    }
}

/// The parts of a received call message.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Received {
    /// Device the message is meant for; other devices of the account ignore it.
    pub destination_device: Option<u32>,
    pub signals: Vec<(u64, Signal)>,
    /// Opaque RingRTC message (group calls, ring responses) and whether it is urgent.
    pub opaque: Option<(Vec<u8>, bool)>,
}

impl Received {
    /// Whether a device with id `device` handles the message.
    pub fn for_device(&self, device: u32) -> bool {
        self.destination_device.is_none_or(|d| d == device || d == 0)
    }
}

/// Splits a received call message into RingRTC signals. Malformed parts are left out (logged by the caller as
/// a count, never with content).
pub fn from_proto(cm: &CallMessage) -> Received {
    let mut signals = Vec::new();
    if let Some(Offer { id: Some(id), opaque: Some(opaque), .. }) = &cm.offer {
        let video = cm.offer.as_ref().is_some_and(|o| o.r#type() == offer::Type::OfferVideoCall);
        signals.push((*id, Signal::Offer { video, opaque: opaque.clone() }));
    }
    if let Some(Answer { id: Some(id), opaque: Some(opaque) }) = &cm.answer {
        signals.push((*id, Signal::Answer { opaque: opaque.clone() }));
    }
    // ICE candidates of the same call travel together.
    for u in &cm.ice_update {
        let (Some(id), Some(opaque)) = (u.id, &u.opaque) else { continue };
        match signals.iter_mut().find(|(i, s)| *i == id && matches!(s, Signal::Ice { .. })) {
            Some((_, Signal::Ice { candidates })) => candidates.push(opaque.clone()),
            _ => signals.push((id, Signal::Ice { candidates: vec![opaque.clone()] })),
        }
    }
    if let Some(Busy { id: Some(id) }) = &cm.busy {
        signals.push((*id, Signal::Busy));
    }
    if let Some(h @ Hangup { id: Some(id), .. }) = &cm.hangup {
        let kind = match (h.r#type(), h.device_id) {
            (hangup::Type::HangupNormal, _) => Some(HangupKind::Normal),
            (hangup::Type::HangupAccepted, Some(d)) => Some(HangupKind::AcceptedOnAnotherDevice(d)),
            (hangup::Type::HangupDeclined, Some(d)) => Some(HangupKind::DeclinedOnAnotherDevice(d)),
            (hangup::Type::HangupBusy, Some(d)) => Some(HangupKind::BusyOnAnotherDevice(d)),
            (hangup::Type::HangupNeedPermission, d) => Some(HangupKind::NeedPermission(d)),
            _ => None,
        };
        if let Some(kind) = kind {
            signals.push((*id, Signal::Hangup(kind)));
        }
    }
    let opaque = cm.opaque.as_ref().and_then(|o| {
        let urgent = o.urgency() == call_message::opaque::Urgency::HandleImmediately;
        o.data.clone().map(|d| (d, urgent))
    });
    Received { destination_device: cm.destination_device_id, signals, opaque }
}

/// Number of parts of a call message that `from_proto` could not use (for the log).
pub fn dropped_parts(cm: &CallMessage, received: &Received) -> usize {
    let parts = usize::from(cm.offer.is_some())
        + usize::from(cm.answer.is_some())
        + cm.ice_update.len()
        + usize::from(cm.busy.is_some())
        + usize::from(cm.hangup.is_some());
    let used: usize = received
        .signals
        .iter()
        .map(|(_, s)| match s {
            Signal::Ice { candidates } => candidates.len(),
            _ => 1,
        })
        .sum();
    parts.saturating_sub(used)
}

/// The call message for a signal of RingRTC, addressed to one device of the recipient (`None`: all of them).
pub fn to_proto(call_id: u64, signal: &Signal, destination_device: Option<u32>) -> CallMessage {
    let mut cm = CallMessage { destination_device_id: destination_device, ..Default::default() };
    match signal {
        Signal::Offer { video, opaque } => {
            let kind = if *video { offer::Type::OfferVideoCall } else { offer::Type::OfferAudioCall };
            cm.offer = Some(Offer { id: Some(call_id), r#type: Some(kind.into()), opaque: Some(opaque.clone()) });
        }
        Signal::Answer { opaque } => cm.answer = Some(Answer { id: Some(call_id), opaque: Some(opaque.clone()) }),
        Signal::Ice { candidates } => {
            cm.ice_update =
                candidates.iter().map(|c| IceUpdate { id: Some(call_id), opaque: Some(c.clone()) }).collect();
        }
        Signal::Hangup(kind) => {
            let (t, device_id) = match *kind {
                HangupKind::Normal => (hangup::Type::HangupNormal, None),
                HangupKind::AcceptedOnAnotherDevice(d) => (hangup::Type::HangupAccepted, Some(d)),
                HangupKind::DeclinedOnAnotherDevice(d) => (hangup::Type::HangupDeclined, Some(d)),
                HangupKind::BusyOnAnotherDevice(d) => (hangup::Type::HangupBusy, Some(d)),
                HangupKind::NeedPermission(d) => (hangup::Type::HangupNeedPermission, d),
            };
            cm.hangup = Some(Hangup { id: Some(call_id), r#type: Some(t.into()), device_id });
        }
        Signal::Busy => cm.busy = Some(Busy { id: Some(call_id) }),
    }
    cm
}

/// The call message carrying an opaque RingRTC message (group calls, rings); `urgent`: handle it at once.
pub fn opaque_to_proto(data: Vec<u8>, urgent: bool) -> CallMessage {
    let urgency = if urgent { call_message::opaque::Urgency::HandleImmediately } else { call_message::opaque::Urgency::Droppable };
    CallMessage { opaque: Some(call_message::Opaque { data: Some(data), urgency: Some(urgency.into()) }), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_signal_survives_the_round_trip() {
        let signals = [
            Signal::Offer { video: true, opaque: vec![1, 2] },
            Signal::Offer { video: false, opaque: vec![3] },
            Signal::Answer { opaque: vec![4, 5] },
            Signal::Ice { candidates: vec![vec![6], vec![7, 8]] },
            Signal::Busy,
            Signal::Hangup(HangupKind::Normal),
            Signal::Hangup(HangupKind::AcceptedOnAnotherDevice(2)),
            Signal::Hangup(HangupKind::DeclinedOnAnotherDevice(3)),
            Signal::Hangup(HangupKind::BusyOnAnotherDevice(4)),
            Signal::Hangup(HangupKind::NeedPermission(None)),
            Signal::Hangup(HangupKind::NeedPermission(Some(5))),
        ];
        for s in signals {
            let cm = to_proto(u64::MAX - 7, &s, Some(2));
            let r = from_proto(&cm);
            assert_eq!(r.signals, vec![(u64::MAX - 7, s.clone())], "{s:?}");
            assert_eq!(r.destination_device, Some(2));
            assert_eq!(dropped_parts(&cm, &r), 0);
        }
    }

    #[test]
    fn incomplete_parts_are_dropped() {
        let cm = CallMessage {
            offer: Some(Offer { id: Some(1), r#type: None, opaque: None }),
            answer: Some(Answer { id: None, opaque: Some(vec![1]) }),
            ice_update: vec![
                IceUpdate { id: Some(9), opaque: Some(vec![1]) },
                IceUpdate { id: Some(9), opaque: None },
                IceUpdate { id: Some(9), opaque: Some(vec![2]) },
            ],
            hangup: Some(Hangup { id: Some(9), r#type: Some(hangup::Type::HangupAccepted.into()), device_id: None }),
            ..Default::default()
        };
        let r = from_proto(&cm);
        assert_eq!(r.signals, vec![(9, Signal::Ice { candidates: vec![vec![1], vec![2]] })]);
        assert_eq!(dropped_parts(&cm, &r), 4);
        assert!(r.for_device(7), "no destination: every device");
    }

    #[test]
    fn destination_device_and_urgency() {
        let r = from_proto(&to_proto(1, &Signal::Busy, Some(3)));
        assert!(r.for_device(3) && !r.for_device(2));
        assert!(Signal::Offer { video: false, opaque: vec![] }.urgent());
        assert!(Signal::Hangup(HangupKind::Normal).urgent());
        assert!(!Signal::Ice { candidates: vec![] }.urgent());
        assert!(!Signal::Answer { opaque: vec![] }.urgent());
    }

    #[test]
    fn opaque_messages_keep_their_urgency() {
        let cm = CallMessage {
            opaque: Some(call_message::Opaque {
                data: Some(vec![1, 2, 3]),
                urgency: Some(call_message::opaque::Urgency::HandleImmediately.into()),
            }),
            ..Default::default()
        };
        assert_eq!(from_proto(&cm).opaque, Some((vec![1, 2, 3], true)));
        let cm = CallMessage { opaque: Some(call_message::Opaque { data: Some(vec![1]), urgency: None }), ..Default::default() };
        assert_eq!(from_proto(&cm).opaque, Some((vec![1], false)));
        assert_eq!(from_proto(&opaque_to_proto(vec![4], true)).opaque, Some((vec![4], true)));
        assert_eq!(from_proto(&opaque_to_proto(vec![5], false)).opaque, Some((vec![5], false)));
    }
}

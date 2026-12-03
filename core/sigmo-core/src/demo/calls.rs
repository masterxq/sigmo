// SPDX-License-Identifier: AGPL-3.0-or-later
//! The other end of demo calls: a second call engine in this process whose microphone is a sine tone and whose
//! camera (in video calls) a moving test picture. It plays
//! every demo person; call messages to a person go to it, its signaling comes back through the demo service's
//! receive queue as messages of that person. A call to a person rings there for two seconds and is accepted;
//! `demo {action:"call"}` lets a person call, `demo {action:"call_end"}` hangs up there.

#[cfg(feature = "calls")]
pub use imp::Peer;
#[cfg(not(feature = "calls"))]
pub use none::Peer;

/// Builds without calls: no partner, demo calls are unavailable.
#[cfg(not(feature = "calls"))]
mod none {
    use std::rc::Rc;

    use anyhow::Result;
    use presage::libsignal_service::proto::CallMessage;
    use presage::libsignal_service::protocol::Aci;

    use super::super::Server;

    #[derive(Default)]
    pub struct Peer;

    impl Peer {
        pub fn receive(&self, _server: &Rc<Server>, _to: Aci, _cm: CallMessage) {}

        pub fn call(&self, _server: &Rc<Server>, _person: Aci, _video: bool) -> Result<()> {
            anyhow::bail!("calls_unavailable")
        }

        pub fn end(&self) -> Result<()> {
            anyhow::bail!("calls_unavailable")
        }
    }
}

#[cfg(feature = "calls")]
mod imp {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::{Rc, Weak};

    use anyhow::{anyhow, Result};
    use presage::libsignal_service::content::ContentBody;
    use presage::libsignal_service::proto::CallMessage;
    use presage::libsignal_service::protocol::{Aci, IdentityKeyStore, ProtocolAddress};
    use presage::model::messages::Received;
    use presage::store::Store;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
    use tracing::{debug, info, warn};
    use uuid::Uuid;

    use super::super::Server;
    use crate::calls::engine::{Engine, Event, Offer, State};
    use crate::calls::signaling::{self, Signal};
    use crate::calls::sys::SysEngine;

    /// How long a demo call rings at the person before they accept it.
    const RING: std::time::Duration = std::time::Duration::from_secs(2);
    /// Device of the demo people.
    const PERSON_DEVICE: u32 = 1;
    /// The tone of the demo people's microphone.
    const TONE_HZ: u32 = 440;

    /// Call messages of this device to a person, handled in order.
    type Inbound = UnboundedSender<(Aci, CallMessage)>;

    struct Running {
        engine: Rc<dyn Engine>,
        inbound: Inbound,
    }

    /// The engine of the demo people, created at the first demo call.
    #[derive(Default)]
    pub struct Peer {
        running: RefCell<Option<Running>>,
        /// The person of each call and whether the person called.
        calls: Rc<RefCell<HashMap<u64, (Aci, bool)>>>,
    }

    impl Peer {
        fn ensure(&self, server: &Rc<Server>) -> Result<(Rc<dyn Engine>, Inbound)> {
            if let Some(r) = self.running.borrow().as_ref() {
                return Ok((r.engine.clone(), r.inbound.clone()));
            }
            let (events_tx, mut events) = unbounded_channel();
            let config = sigmo_calls_sys::EngineConfig {
                audio: sigmo_calls_sys::Audio::Tone { hz: TONE_HZ },
                camera: sigmo_calls_sys::Camera::Pattern,
                main: false,
                field_trials: String::new(),
            };
            let engine: Rc<dyn Engine> = Rc::new(SysEngine::new(&config, events_tx, Uuid::from(server.me))?);
            info!("demo call partner started");
            let (inbound, mut from_us) = unbounded_channel::<(Aci, CallMessage)>();
            // Our call messages: the person's engine takes them like the person's phone would.
            let (e, s) = (Rc::downgrade(&engine), Rc::downgrade(server));
            let calls = self.calls.clone();
            tokio::task::spawn_local(async move {
                while let Some((person, cm)) = from_us.recv().await {
                    let (Some(e), Some(s)) = (e.upgrade(), s.upgrade()) else { break };
                    if let Err(err) = take(&s, &*e, &calls, person, &cm).await {
                        warn!(error = %err, "demo call partner dropped a message");
                    }
                }
            });
            // The person's engine: its signaling goes to us, it accepts calls after ringing.
            let (e, s) = (Rc::downgrade(&engine), Rc::downgrade(server));
            let calls = self.calls.clone();
            tokio::task::spawn_local(async move {
                while let Some(ev) = events.recv().await {
                    let (Some(e), Some(s)) = (e.upgrade(), s.upgrade()) else { break };
                    on_event(&s, &e, &calls, ev);
                }
            });
            *self.running.borrow_mut() = Some(Running { engine: engine.clone(), inbound: inbound.clone() });
            Ok((engine, inbound))
        }

        /// A call message of this device to `to` (a demo person).
        pub fn receive(&self, server: &Rc<Server>, to: Aci, cm: CallMessage) {
            match self.ensure(server) {
                Ok((_, inbound)) => {
                    let _ = inbound.send((to, cm));
                }
                Err(e) => debug!(error = %e, "no demo call partner"),
            }
        }

        /// `demo {action:"call"}`: the person calls us.
        pub fn call(&self, server: &Rc<Server>, person: Aci, video: bool) -> Result<()> {
            let (engine, _) = self.ensure(server)?;
            let me = Uuid::from(server.me).to_string();
            let call_id = engine.start(&me, video, PERSON_DEVICE)?;
            self.calls.borrow_mut().insert(call_id, (person, true));
            info!(call_id, video, "demo person calls");
            Ok(())
        }

        /// `demo {action:"call_end"}`: the person hangs up.
        pub fn end(&self) -> Result<()> {
            let engine = self.running.borrow().as_ref().map(|r| r.engine.clone());
            let engine = engine.ok_or_else(|| anyhow!("not_found"))?;
            engine.hangup()
        }
    }

    /// Identity keys as the person's engine sees them: ours (the caller's or callee's), then the person's.
    async fn keys(server: &Server, person: Aci) -> Result<(Vec<u8>, Vec<u8>)> {
        let store = server.store.aci_protocol_store();
        let ours = store.get_identity_key_pair().await?;
        let address = ProtocolAddress::new(Uuid::from(person).to_string(), 1u8.try_into()?);
        let theirs = store.get_identity(&address).await?.ok_or_else(|| anyhow!("no identity of the demo person"))?;
        Ok((ours.public_key().public_key_bytes().to_vec(), theirs.public_key().public_key_bytes().to_vec()))
    }

    async fn take(
        server: &Server,
        engine: &dyn Engine,
        calls: &RefCell<HashMap<u64, (Aci, bool)>>,
        person: Aci,
        cm: &CallMessage,
    ) -> Result<()> {
        let me = Uuid::from(server.me).to_string();
        let our_device = server.account().device_id;
        for (call_id, signal) in signaling::from_proto(cm).signals {
            match signal {
                Signal::Offer { video, opaque } => {
                    let (ours, theirs) = keys(server, person).await?;
                    calls.borrow_mut().insert(call_id, (person, false));
                    let offer = Offer {
                        video,
                        opaque,
                        age: std::time::Duration::ZERO,
                        sender_device: our_device,
                        receiver_device: PERSON_DEVICE,
                        sender_identity: ours,
                        receiver_identity: theirs,
                    };
                    engine.received_offer(&me, call_id, offer)?;
                }
                Signal::Answer { opaque } => {
                    let (ours, theirs) = keys(server, person).await?;
                    engine.received_answer(&me, call_id, our_device, opaque, ours, theirs)?;
                }
                Signal::Ice { candidates } => engine.received_ice(&me, call_id, our_device, candidates)?,
                Signal::Hangup(h) => engine.received_hangup(&me, call_id, our_device, h)?,
                Signal::Busy => engine.received_busy(&me, call_id, our_device)?,
            }
        }
        Ok(())
    }

    fn on_event(server: &Rc<Server>, engine: &Rc<dyn Engine>, calls: &Rc<RefCell<HashMap<u64, (Aci, bool)>>>, ev: Event) {
        let person = |call_id: u64| calls.borrow().get(&call_id).copied();
        match ev {
            Event::Send { call_id, device, signal, .. } => {
                let Some((person, _)) = person(call_id) else {
                    debug!(call_id, "demo call partner: signaling of an unknown call");
                    return;
                };
                let cm = signaling::to_proto(call_id, &signal, device);
                let ts = crate::timeline::now_ms() as u64;
                let content = server.content(person, PERSON_DEVICE as u8, ts, ContentBody::CallMessage(cm));
                server.push(Received::Content(Box::new(content)));
                if let Err(e) = engine.message_sent(call_id, true) {
                    debug!(error = %e, "demo call partner");
                }
            }
            Event::Start { call_id, video, .. } => {
                // The person sends the test picture in video calls.
                if let Err(e) = engine.set_video(video) {
                    debug!(error = %e, "demo call partner");
                }
                if let Err(e) = engine.proceed(call_id, Vec::new(), false, false) {
                    warn!(call_id, error = %e, "demo call partner cannot proceed");
                }
            }
            Event::State { call_id, state: State::Ringing } if person(call_id).is_some_and(|(_, called)| !called) => {
                // Our call rings at the person, who accepts it after a moment.
                let engine = Rc::downgrade(engine);
                tokio::task::spawn_local(async move {
                    tokio::time::sleep(RING).await;
                    if let Some(e) = Weak::upgrade(&engine) {
                        if let Err(err) = e.accept(call_id) {
                            debug!(call_id, error = %err, "demo call ended before it was accepted");
                        }
                    }
                });
            }
            // The person stays known for the call id: RingRTC may still send a hangup after the end.
            Event::Ended { call_id, reason } => debug!(call_id, reason = ?reason, "demo call ended at the person"),
            _ => {}
        }
    }
}

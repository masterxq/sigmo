// SPDX-License-Identifier: AGPL-3.0-or-later
//! Account state: loading, linking as secondary device, registering as primary device.
//!
//! Primary registration keeps one verification session across calls. Signal only offers a voice call
//! after an SMS was requested in the same session (`nextCall`), and presage's `Manager::register`
//! creates a new session per call. So the session id and its unidentified websocket live here, and
//! `register_primary` with `transport: "voice"` reuses them.

use std::rc::Rc;
use std::time::{Duration, Instant};
use std::str::FromStr;

use anyhow::{anyhow, bail, Context, Result};
use futures::channel::oneshot;
use presage::libsignal_service::prelude::phonenumber::PhoneNumber;
use presage::libsignal_service::protocol::{IdentityKeyPair, IdentityKeyStore};
use presage::libsignal_service::provisioning::{generate_registration_id, ProvisioningError};
use presage::libsignal_service::push_service::ServiceError;
use presage::libsignal_service::websocket::account::{AccountAttributes, DeviceCapabilities};
use presage::libsignal_service::websocket::registration::{
    RegistrationMethod, RegistrationSessionMetadataResponse, VerificationTransport, VerifyAccountResponse,
};
use presage::libsignal_service::websocket::{self, SignalWebSocket};
use presage::libsignal_service::zkgroup::profiles::ProfileKey;
use presage::manager::Linking;
use presage::store::{ContentsStore, StateStore, Store};
use presage::Manager;
use presage_store_sqlite::SqliteStore;
use rand::distr::{Alphanumeric, SampleString};
use rand::RngCore;
use serde_json::{json, Value};
use tracing::{debug, info, warn};

use crate::core::Core;
use crate::net::Net;
use crate::presage_ext::{self, USER_AGENT};

/// A verification session of a primary registration in progress.
pub struct RegistrationSession {
    phone: PhoneNumber,
    session_id: String,
    password: String,
    ws: SignalWebSocket<websocket::Unidentified>,
    /// A code was requested by SMS in this session (sent or refused); the server offers a call only after that.
    sms_tried: bool,
}

fn set_state(core: &Core, state: &str) {
    if let Err(e) = core.db.borrow().kv_set("state", state) {
        warn!(error = %e, "cannot store the account state");
    }
    core.emit_account_state();
}

/// State without a usable registration: `unlinked` while the data of an account is still here (the service
/// stopped accepting this device, or linking it again was cancelled), else `unregistered`.
fn idle_state(core: &Core) -> &'static str {
    if core.db.borrow().self_aci().is_empty() {
        "unregistered"
    } else {
        "unlinked"
    }
}

/// Called once when the core starts: loads a registered account if there is one. Never touches the network.
pub async fn load_on_start(core: &Rc<Core>) {
    if core.db.borrow().kv_get("state").ok().flatten().as_deref() == Some("unlinked") {
        // The service refused this device; its registration is not loaded again.
        set_state(core, "unlinked");
        return;
    }
    if let Some(demo) = core.demo.clone() {
        let known = core.db.borrow().kv_get("state").ok().flatten().as_deref() == Some("registered");
        if known || demo.options().registered {
            if !known {
                if let Err(e) = crate::demo::provision(core, &demo).await {
                    warn!(error = %e, "cannot set up the demo account");
                }
            }
            activate(core, Net::Demo(demo)).await;
            return;
        }
        set_state(core, "unregistered");
        return;
    }
    if core.store.is_registered().await {
        match Manager::load_registered(core.store.clone()).await {
            Ok(manager) => {
                activate(core, Net::Signal(manager)).await;
                return;
            }
            Err(e) => {
                // A local fault, no proof that the service refuses the device: the stored state stays and the next
                // start tries again. Nothing is sent meanwhile.
                warn!(error = %e, "cannot load the account");
                core.emit_error("account", format!("cannot load account: {e}"));
                core.emit_account_state();
                return;
            }
        }
    }
    set_state(core, idle_state(core));
}

/// The device has account data but is not linked: unlinked, or being linked or registered again. (Not when the
/// stored registration could not be loaded at start: that may pass.)
pub(crate) fn not_linked(core: &Core) -> bool {
    if core.registered() {
        return false;
    }
    let db = core.db.borrow();
    !db.self_aci().is_empty() && db.kv_get("state").ok().flatten().as_deref() != Some("registered")
}

/// Refusals of the credentials, each at least `recheck_interval` after the one before, that prove the device is no
/// longer accepted. A single refusal can be a fault of the service.
const REFUSALS_TO_UNLINK: u32 = 3;
/// Time between two counted refusals: three of them span ten minutes.
const AUTH_RECHECK: Duration = Duration::from_secs(5 * 60);

fn recheck_interval(core: &Core) -> Duration {
    core.demo.as_ref().map_or(AUTH_RECHECK, |d| d.options().auth_recheck)
}

/// Asks the service whether it still accepts this device, after the connection ended with an error or a request
/// was refused. Signal refuses the credentials of a device that was unlinked (or of an account whose number was
/// registered elsewhere) from then on; such a device must not reconnect forever. Being unlinked is never assumed
/// lightly, as it ends sending (`unlinked`): only a refusal (401) counts, and only `REFUSALS_TO_UNLINK` of them
/// spread over minutes without an acceptance in between. Errors, other answers (403 of a blocked address, rate
/// limits, server trouble) and lost connections count neither way. After a refusal the core asks again by itself
/// until the question is settled.
pub async fn check_authorized(core: &Rc<Core>) {
    let Ok(net) = core.net() else { return };
    if core.auth_check.replace(true) {
        return;
    }
    let epoch = core.epoch.get();
    let answer = net.authorized().await;
    core.auth_check.set(false);
    if core.epoch.get() != epoch {
        return;
    }
    match answer {
        Ok(true) => {
            if core.auth_refusals.replace((0, None)).0 > 0 {
                info!("the service accepts this device again");
            }
        }
        Ok(false) => {
            // Monotonic time: a clock set forward never makes refusals count sooner.
            let now = Instant::now();
            let interval = recheck_interval(core);
            let (mut count, last) = core.auth_refusals.get();
            let last = match last {
                Some(last) if now.duration_since(last) < interval => last,
                _ => {
                    count += 1;
                    core.auth_refusals.set((count, Some(now)));
                    now
                }
            };
            if count >= REFUSALS_TO_UNLINK {
                unlinked(core);
                return;
            }
            warn!(count, "the service refused the credentials of this device; asking again later");
            schedule_recheck(core, (last + interval).saturating_duration_since(now));
        }
        Err(e) => {
            debug!(error = %e, "cannot check the credentials");
            // After a refusal the question stays open until it is answered.
            if core.auth_refusals.get().0 > 0 {
                schedule_recheck(core, recheck_interval(core));
            }
        }
    }
}

/// Checks the credentials again after `wait` (once, however often it is asked for).
fn schedule_recheck(core: &Rc<Core>, wait: Duration) {
    if core.auth_recheck_due.replace(true) {
        return;
    }
    let core = core.clone();
    let epoch = core.epoch.get();
    tokio::task::spawn_local(async move {
        tokio::time::sleep(wait).await;
        core.auth_recheck_due.set(false);
        if core.epoch.get() == epoch {
            Box::pin(check_authorized(&core)).await;
        }
    });
}

/// The service no longer accepts this device. The registration is dropped from use, the data stays: the chats
/// remain until the user links or registers again (the same account keeps them) or removes the account.
fn unlinked(core: &Rc<Core>) {
    let primary = core.db.borrow().kv_get("primary").ok().flatten().as_deref() == Some("1");
    warn!(primary, "the service no longer accepts this device (unlinked or registered elsewhere)");
    core.epoch.set(core.epoch.get() + 1);
    core.profile_queue.borrow_mut().clear();
    crate::receive::stop(core);
    core.net.borrow_mut().take();
    // Nothing queued goes out later, not even after linking again: it would arrive out of its time (failed before the
    // state says so). A challenge of the old registration no longer holds anything up.
    crate::send::give_up_all(core, "not_linked");
    core.proof_required.borrow_mut().take();
    set_state(core, "unlinked");
    core.scheduled_wake.notify_one();
}

/// Files of the account outside the databases.
fn remove_account_files(core: &Core) {
    for dir in [core.attachments_dir(), core.avatars_dir(), core.stickers_dir()] {
        if let Err(e) = std::fs::remove_dir_all(&dir) {
            if e.kind() != std::io::ErrorKind::NotFound {
                warn!(error = %e, "cannot remove account files");
            }
        }
    }
}

/// This device was just linked or registered: sync phases and storage service mirror of an earlier registration
/// (kept with the chats of the same account) start over.
fn forget_device_state(core: &Core) {
    let db = core.db.borrow();
    if let Err(e) = crate::sync::forget_phases(&db).and_then(|()| crate::storage::forget_device_state(&db)) {
        warn!(error = %e, "cannot reset the sync state");
    }
}

/// Makes a registered account the active one and publishes its state. Local only (no network).
pub(crate) async fn activate(core: &Rc<Core>, net: Net) {
    let account = net.account();
    let aci = account.aci.service_id_string();
    let previous = core.db.borrow().self_aci().to_owned();
    if !previous.is_empty() && previous != aci {
        // The timeline belongs to another account (for example after the protocol store was lost and a
        // different number was linked): never mix histories.
        warn!("timeline belongs to another account, clearing it");
        if let Err(e) = core.db.borrow_mut().clear_account_data() {
            warn!(error = %e, "cannot clear the old timeline");
        }
        remove_account_files(core);
    }
    let (number, device_id, primary) = (account.number, account.device_id, account.primary);
    let own_key = match core.store.aci_protocol_store().get_identity_key_pair().await {
        Ok(kp) => Some(hex::encode(kp.identity_key().serialize())),
        Err(e) => {
            warn!(error = %e, "cannot read the own identity key");
            None
        }
    };
    let stored = (|| -> Result<()> {
        let mut db = core.db.borrow_mut();
        db.set_self_aci(&aci)?;
        db.kv_set("number", &number)?;
        db.kv_set("device_id", &device_id.to_string())?;
        db.kv_set("primary", if primary { "1" } else { "0" })?;
        if let Some(k) = &own_key {
            db.kv_set("identity_key", k)?;
        }
        db.ensure_thread(crate::ids::SELF_THREAD, "self", "")?;
        db.kv_set("state", "registered")?;
        Ok(())
    })();
    if let Err(e) = stored {
        warn!(error = %e, "cannot store the account");
        core.emit_error("account", format!("cannot store account: {e}"));
    }
    info!(primary, device_id, "account loaded");
    core.auth_refusals.set((0, None));
    *core.net.borrow_mut() = Some(net);
    // Versions before the presage change kept a copy of every message there.
    crate::presage_ext::prune_message_store(core).await;
    core.emit_account_state();
    crate::groups::sync_all_from_store(core).await;
    tokio::task::spawn_local({
        let core = core.clone();
        async move { crate::groups::fetch_all_once_for_announcements(&core).await }
    });
    // Our own name and avatar, possibly changed on another device.
    if !aci.is_empty() {
        crate::profile::schedule_profile_fetch(core, &aci);
    }
    if let Some(demo) = core.demo.clone() {
        Box::pin(crate::demo::after_activate(core, &demo)).await;
    }
}

// ---------------------------------------------------------------------------------------------------- linking

/// Starts a new attempt; earlier ones count as cancelled.
fn next_linking_attempt(core: &Core) -> u64 {
    if let Some(prev) = core.linking.borrow_mut().take() {
        prev.abort();
    }
    core.linking_attempt.set(core.linking_attempt.get() + 1);
    core.linking_attempt.get()
}

fn linking_error(e: &presage::Error<presage_store_sqlite::SqliteStoreError>) -> anyhow::Error {
    use presage::Error as E;
    match e {
        // The provisioning socket closed before the primary device sent the account (the code expired).
        E::NoProvisioningMessageReceived
        | E::ProvisioningError(ProvisioningError::MissingMessage | ProvisioningError::WsClosing | ProvisioningError::WsError { .. }) => {
            anyhow!("provisioning_expired")
        }
        other => anyhow!("linking_failed: {other}"),
    }
}

pub async fn link_secondary(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    if core.registered() {
        bail!("already_registered");
    }
    let device_name = cmd["device_name"].as_str().filter(|s| !s.is_empty()).unwrap_or("Sigmo").to_owned();
    let attempt = next_linking_attempt(core);
    set_state(core, "linking");

    let (tx, rx) = oneshot::channel();
    let task = if core.demo.is_some() {
        let core = core.clone();
        tokio::task::spawn_local(async move { crate::demo::link(&core, tx).await })
    } else {
        let store = core.store.clone();
        let servers = core.config.servers;
        tokio::task::spawn_local(async move {
            Manager::<SqliteStore, Linking>::link_secondary_device(store, servers, device_name, tx)
                .await
                .map(Net::Signal)
                .map_err(|e| linking_error(&e))
        })
    };
    *core.linking.borrow_mut() = Some(task.abort_handle());

    let emit = core.emit.clone();
    tokio::task::spawn_local(async move {
        if let Ok(url) = rx.await {
            info!("provisioning code ready");
            emit.emit("provisioning_url", json!({"url": url.to_string()}));
        }
    });

    let res = task.await;
    // A newer attempt or `cancel_linking` owns the state now.
    let current = core.linking_attempt.get() == attempt;
    if current {
        core.linking.borrow_mut().take();
    }
    match res {
        Ok(Ok(net)) => {
            info!("linked as secondary device");
            forget_device_state(core);
            activate(core, net).await;
            crate::sync::after_linking(core);
            Ok(json!({}))
        }
        Ok(Err(err)) => {
            warn!(error = %err, "linking failed");
            if current {
                set_state(core, idle_state(core));
            }
            Err(err)
        }
        Err(_) => {
            if current {
                set_state(core, idle_state(core));
            }
            Err(anyhow!("cancelled"))
        }
    }
}

/// `cancel_linking`: ends a running `link_secondary` (it answers `cancelled`).
pub fn cancel_linking(core: &Rc<Core>) -> Result<Value> {
    if core.registered() {
        bail!("already_registered");
    }
    let running = core.linking.borrow().is_some();
    next_linking_attempt(core);
    if running {
        info!("linking cancelled");
        set_state(core, idle_state(core));
    }
    Ok(json!({"cancelled": running}))
}

// ----------------------------------------------------------------------------------------------- registration

fn emit_step(core: &Core, step: &str, extra: Value) -> Value {
    let mut v = json!({"step": step});
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    core.emit.emit("registration", v.clone());
    v
}

fn session_info(s: &RegistrationSessionMetadataResponse) -> Value {
    json!({"next_sms": s.next_sms, "next_call": s.next_call, "next_verification_attempt": s.next_verification_attempt})
}

/// Takes the open session for this number, or creates one. The websocket is reopened when it was closed;
/// the session itself lives on the server and is identified by its id.
async fn session_for(core: &Core, phone: &PhoneNumber) -> Result<(RegistrationSession, Option<RegistrationSessionMetadataResponse>)> {
    let existing = core.registration.borrow_mut().take();
    if let Some(mut s) = existing {
        if &s.phone == phone {
            if s.ws.is_closed() {
                s.ws = presage_ext::unidentified_websocket(core.config.servers).await?;
            }
            return Ok((s, None));
        }
    }
    let mut ws = presage_ext::unidentified_websocket(core.config.servers).await?;
    let meta = ws.create_verification_session(&phone.to_string(), None, None, None).await?;
    let password = Alphanumeric.sample_string(&mut rand::rng(), 24);
    Ok((
        RegistrationSession { phone: phone.clone(), session_id: meta.id.clone(), password, ws, sms_tried: false },
        Some(meta),
    ))
}

pub async fn register_primary(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    if core.registered() {
        bail!("already_registered");
    }
    let phone = PhoneNumber::from_str(cmd["phone"].as_str().unwrap_or_default()).context("invalid phone number")?;
    let voice = cmd["transport"].as_str() == Some("voice");
    let captcha = cmd["captcha"].as_str().filter(|c| !c.is_empty()).map(|c| {
        let c = c.trim();
        let c = c.strip_prefix("signalcaptcha://").unwrap_or(c);
        c.strip_suffix('/').unwrap_or(c).to_owned()
    });
    set_state(core, "registering");
    let sms_tried = match &core.demo {
        Some(demo) => demo.sms_tried(&phone.to_string()),
        None => core.registration.borrow().as_ref().is_some_and(|s| s.phone == phone && s.sms_tried),
    };
    let mut result = request(core, &phone, captcha.as_deref(), voice).await;
    // The server offers a call only after an SMS was tried in the session. A call asked for first is refused; then
    // the SMS goes out and the call is offered once the server allows it.
    let voice_refused =
        voice && !sms_tried && matches!(result, Err(RegError::VoiceLater(_) | RegError::Failed(..)));
    if voice_refused {
        info!("a call is not possible before an SMS, requesting an SMS");
        result = request(core, &phone, None, false).await;
    }
    match result {
        Ok(meta) => {
            let mut info = session_info(&meta);
            info["transport"] = json!(if voice && !voice_refused { "voice" } else { "sms" });
            if voice_refused {
                info["voice_refused"] = json!(true);
            }
            let v = emit_step(core, "code_sent", info);
            if let Some(n) = meta.next_call {
                emit_step(core, "voice_available", json!({"in_seconds": n}));
            }
            Ok(v)
        }
        Err(RegError::Captcha) => Ok(emit_step(core, "captcha_required", json!({}))),
        Err(RegError::VoiceLater(n)) => Ok(emit_step(core, "voice_available", json!({"in_seconds": n}))),
        Err(RegError::SmsUnavailable(n)) => {
            Ok(emit_step(core, "voice_available", json!({"in_seconds": n, "sms_unavailable": true})))
        }
        Err(RegError::Failed(msg, extra)) => {
            let mut extra = extra;
            extra["message"] = json!(msg.clone());
            emit_step(core, "failed", extra);
            Err(anyhow!(msg))
        }
        Err(RegError::SessionGone) => {
            emit_step(core, "failed", json!({"message": "verification session expired"}));
            Err(anyhow!("session_expired"))
        }
    }
}

/// Requests a code by SMS or call, from the demo or the server.
async fn request(
    core: &Core,
    phone: &PhoneNumber,
    captcha: Option<&str>,
    voice: bool,
) -> std::result::Result<RegistrationSessionMetadataResponse, RegError> {
    use crate::demo::DemoCode;
    match &core.demo {
        Some(demo) => match demo.request_code(&phone.to_string(), captcha, voice) {
            DemoCode::Captcha => Err(RegError::Captcha),
            DemoCode::SmsRefused => Err(RegError::SmsUnavailable(0)),
            DemoCode::CallNotYet(n) => Err(RegError::VoiceLater(n)),
            DemoCode::Sent(meta) => Ok(meta),
        },
        None => request_in_session(core, phone, captcha, voice).await,
    }
}

/// Requests a code in the verification session of `phone`, which is kept for the next call (one retry with a
/// fresh session when the server forgot ours).
async fn request_in_session(
    core: &Core,
    phone: &PhoneNumber,
    captcha: Option<&str>,
    voice: bool,
) -> std::result::Result<RegistrationSessionMetadataResponse, RegError> {
    let mut retried = false;
    loop {
        let (mut session, created) =
            session_for(core, phone).await.map_err(|e| RegError::Failed(format!("{e:#}"), json!({})))?;
        match request_code(&mut session, created, captcha, voice).await {
            Err(RegError::SessionGone) if !retried => retried = true,
            Err(RegError::SessionGone) => return Err(RegError::SessionGone),
            other => {
                *core.registration.borrow_mut() = Some(session);
                return other;
            }
        }
    }
}

enum RegError {
    Captcha,
    VoiceLater(i32),
    /// SMS was refused for this number; a call is possible in `n` seconds.
    SmsUnavailable(i32),
    SessionGone,
    Failed(String, Value),
}

async fn request_code(
    s: &mut RegistrationSession,
    created: Option<RegistrationSessionMetadataResponse>,
    captcha: Option<&str>,
    voice: bool,
) -> std::result::Result<RegistrationSessionMetadataResponse, RegError> {
    let mut meta = created;
    if let Some(c) = captcha {
        meta = Some(
            s.ws.patch_verification_session(&s.session_id, None, None, None, Some(c), None)
                .await
                .map_err(|e| {
                    warn!("captcha not accepted: {e}");
                    map_service_error(e)
                })?,
        );
    }
    if let Some(m) = &meta {
        if !m.allowed_to_request_code {
            if m.captcha_required() {
                return Err(RegError::Captcha);
            }
            if m.push_challenge_required() {
                return Err(RegError::Failed("push challenge required".into(), session_info(m)));
            }
        }
    }
    let transport = if voice { VerificationTransport::Voice } else { VerificationTransport::Sms };
    let result = s.ws.request_verification_code(&s.session_id, USER_AGENT, transport).await;
    if !voice && matches!(result, Ok(_) | Err(ServiceError::InvalidTransportMode(_))) {
        s.sms_tried = true;
    }
    result.map_err(|e| match e {
        ServiceError::InvalidTransportMode(m) | ServiceError::RegistrationSessionConflict(m) if voice => {
            match m.next_call {
                Some(n) => RegError::VoiceLater(n),
                None if m.captcha_required() => RegError::Captcha,
                None => RegError::Failed("voice call not available".into(), session_info(&m)),
            }
        }
        // The number cannot receive SMS (a landline, for example); the server then offers a call right away.
        ServiceError::InvalidTransportMode(m) => match m.next_call {
            Some(n) => RegError::SmsUnavailable(n),
            None => RegError::Failed("sms_unavailable".into(), session_info(&m)),
        },
        other => map_service_error(other),
    })
}

fn map_service_error(e: ServiceError) -> RegError {
    match e {
        ServiceError::NoSuchSession | ServiceError::InvalidVerificationSessionId => RegError::SessionGone,
        ServiceError::TokenNotAccepted(_) => RegError::Captcha,
        ServiceError::RegistrationSessionConflict(m) if m.captcha_required() => RegError::Captcha,
        ServiceError::VerificationSessionRateLimited { session, retry_after } => {
            let mut info = session_info(&session);
            info["retry_after"] = json!(retry_after.map(|d| d.num_seconds()));
            RegError::Failed("rate_limited".into(), info)
        }
        ServiceError::RateLimitExceeded { retry_after } => RegError::Failed(
            "rate_limited".into(),
            json!({"retry_after": retry_after.map(|d| d.num_seconds())}),
        ),
        other => RegError::Failed(other.to_string(), json!({})),
    }
}

pub async fn confirm_code(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let code: String = cmd["code"].as_str().unwrap_or_default().chars().filter(|c| c.is_ascii_digit()).collect();
    if code.is_empty() {
        bail!("missing code");
    }
    if let Some(demo) = core.demo.clone() {
        return match demo.confirm_code(&code) {
            Ok(()) => {
                crate::demo::provision(core, &demo).await?;
                info!("registered as primary device");
                forget_device_state(core);
                activate(core, Net::Demo(demo.clone())).await;
                Ok(json!({"aci": demo.me().service_id_string()}))
            }
            Err("wrong_code") => {
                emit_step(core, "failed", json!({"message": "wrong code"}));
                bail!("wrong_code")
            }
            Err("registration_lock") => {
                emit_step(core, "failed", json!({"message": "registration_lock", "time_remaining": 86_400_000}));
                bail!("registration_lock")
            }
            Err(other) => bail!(other),
        };
    }
    let mut session = core.registration.borrow_mut().take().ok_or_else(|| anyhow!("no_registration_session"))?;
    if session.ws.is_closed() {
        session.ws = presage_ext::unidentified_websocket(core.config.servers).await?;
    }
    let meta = match session.ws.submit_verification_code(&session.session_id, &code).await {
        Ok(m) => m,
        Err(e) => {
            let gone = matches!(e, ServiceError::NoSuchSession | ServiceError::InvalidVerificationSessionId);
            if !gone {
                *core.registration.borrow_mut() = Some(session);
            }
            emit_step(core, "failed", json!({"message": e.to_string()}));
            return Err(e.into());
        }
    };
    if !meta.verified {
        *core.registration.borrow_mut() = Some(session);
        emit_step(core, "failed", json!({"message": "wrong code"}));
        bail!("wrong_code");
    }

    let mut store = core.store.clone();
    let mut rng = rand::rng();
    let registration_id = generate_registration_id(&mut rng);
    let pni_registration_id = generate_registration_id(&mut rng);
    let mut pk = [0u8; 32];
    rng.fill_bytes(&mut pk);
    let profile_key = ProfileKey::generate(pk);
    store.clear_registration().await?;
    store.set_aci_identity_key_pair(IdentityKeyPair::generate(&mut rng)).await?;
    store.set_pni_identity_key_pair(IdentityKeyPair::generate(&mut rng)).await?;

    // The registration lock needs the SVR2 master key, which this client cannot restore yet.
    let registration_lock: Option<String> = None;
    let attrs = AccountAttributes {
        fetches_messages: true,
        registration_id,
        pni_registration_id,
        name: None,
        registration_lock,
        unidentified_access_key: Some(profile_key.derive_access_key().to_vec()),
        unrestricted_unidentified_access: false,
        capabilities: Some(DeviceCapabilities {
            storage: true,
            transfer: false,
            attachment_backfill: false,
            spqr: true,
            profiles_v2: false,
            username_change_sync_message: true,
        }),
        discoverable_by_phone_number: true,
        recovery_password: None,
        video: false,
        voice: false,
    };
    let res = session
        .ws
        .register_account(
            &mut rng,
            RegistrationMethod::SessionId(&session.session_id),
            None,
            attrs,
            &mut store.aci_protocol_store(),
            &mut store.pni_protocol_store(),
            true,
            session.phone.clone(),
            &session.password,
        )
        .await;
    let VerifyAccountResponse { aci, pni, .. } = match res {
        Ok(r) => r,
        Err(ProvisioningError::ServiceError(ServiceError::Locked(lock))) => {
            // Restoring a registration lock needs the PIN and SVR2, which this client does not support.
            emit_step(core, "failed", json!({"message": "registration_lock", "time_remaining": lock.time_remaining}));
            bail!("registration_lock");
        }
        Err(e) => {
            *core.registration.borrow_mut() = Some(session);
            emit_step(core, "failed", json!({"message": e.to_string()}));
            return Err(e.into());
        }
    };
    let data = presage_ext::registration_data(presage_ext::NewPrimary {
        servers: core.config.servers,
        phone_number: &session.phone,
        aci,
        pni,
        password: &session.password,
        registration_id,
        pni_registration_id,
        profile_key,
    })?;
    store.save_registration_data(&data).await?;
    let manager = Manager::load_registered(store).await?;
    info!("registered as primary device");
    forget_device_state(core);
    activate(core, Net::Signal(manager)).await;
    Ok(json!({"aci": aci.to_string()}))
}

// ------------------------------------------------------------------------------------------------- devices

pub async fn devices(core: &Rc<Core>) -> Result<Value> {
    let net = core.net()?;
    let own = net.account().device_id;
    let devices: Vec<Value> = net
        .devices()
        .await?
        .into_iter()
        .map(|d| {
            json!({
                "id": d.id,
                "name": d.name,
                "created": d.created,
                "last_seen": d.last_seen,
                "this_device": d.id == own,
            })
        })
        .collect();
    Ok(json!({"devices": devices}))
}

/// As the primary device: links a new device from the address in its QR code.
pub async fn link_device(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let mut net = core.net()?;
    net.link_device(cmd["url"].as_str().unwrap_or_default()).await?;
    Ok(json!({}))
}

pub async fn unlink_device(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let net = core.net()?;
    let id = cmd["device_id"].as_u64().ok_or_else(|| anyhow!("missing device_id"))?;
    net.unlink_device(u32::try_from(id)?).await?;
    Ok(json!({}))
}

/// Removes the account from this device. A linked device also unlinks itself on the server.
pub async fn logout(core: &Rc<Core>) -> Result<Value> {
    // Background work of this account stops writing from here on.
    core.epoch.set(core.epoch.get() + 1);
    core.profile_queue.borrow_mut().clear();
    crate::calls::account_gone(core);
    crate::receive::stop_and_wait(core, std::time::Duration::from_secs(2)).await;
    next_linking_attempt(core);
    core.registration.borrow_mut().take();
    let net = core.net.borrow_mut().take();
    if let Some(net) = &net {
        if let Err(e) = net.unlink_self().await {
            warn!(error = %e, "unlinking this device failed");
        }
    }
    let mut store = core.store.clone();
    store.clear_registration().await?;
    store.clear_contents().await?;
    core.db.borrow_mut().clear_account_data()?;
    remove_account_files(core);
    info!("logged out");
    set_state(core, "unregistered");
    core.emit_unread_total();
    Ok(json!({}))
}

// SPDX-License-Identifier: AGPL-3.0-or-later
//! Account state: loading, linking as secondary device, registering as primary device.
//!
//! Primary registration keeps one verification session across calls. Signal only offers a voice call
//! after an SMS was requested in the same session (`nextCall`), and presage's `Manager::register`
//! creates a new session per call. So the session id and its unidentified websocket live here, and
//! `register_primary` with `transport: "voice"` reuses them.

use std::rc::Rc;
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
use presage::manager::{Linking, Registered, RegistrationType};
use presage::store::{ContentsStore, StateStore, Store};
use presage::Manager;
use presage_store_sqlite::SqliteStore;
use rand::distr::{Alphanumeric, SampleString};
use rand::RngCore;
use serde_json::{json, Value};
use tracing::{info, warn};

use crate::core::Core;
use crate::presage_ext::{self, USER_AGENT};

/// A verification session of a primary registration in progress.
pub struct RegistrationSession {
    phone: PhoneNumber,
    session_id: String,
    password: String,
    ws: SignalWebSocket<websocket::Unidentified>,
}

fn set_state(core: &Core, state: &str) {
    let _ = core.db.borrow().kv_set("state", state);
    core.emit_account_state();
}

/// Called once when the core starts: loads a registered account if there is one.
pub async fn load_on_start(core: &Rc<Core>) {
    if core.store.is_registered().await {
        match Manager::load_registered(core.store.clone()).await {
            Ok(manager) => {
                activate(core, manager).await;
                return;
            }
            Err(e) => core.emit_error("account", format!("cannot load account: {e}")),
        }
    }
    let _ = core.db.borrow().kv_set("state", "unregistered");
    core.emit_account_state();
}

/// Makes a registered manager the active account and publishes its state.
pub(crate) async fn activate(core: &Rc<Core>, manager: Manager<SqliteStore, Registered>) {
    let data = manager.registration_data();
    let aci = data.service_ids.aci.to_string();
    let previous = core.db.borrow().self_aci().to_owned();
    if !previous.is_empty() && previous != aci {
        // The timeline belongs to another account (for example after the protocol store was lost and a
        // different number was linked): never mix histories.
        warn!("timeline belongs to another account, clearing it");
        if let Err(e) = core.db.borrow_mut().clear_account_data() {
            warn!(error = %e, "cannot clear the old timeline");
        }
        let _ = std::fs::remove_dir_all(core.attachments_dir());
        let _ = std::fs::remove_dir_all(core.avatars_dir());
    }
    let number = data.phone_number.to_string();
    let device_id = u32::from(manager.device_id());
    let primary = manager.registration_type() == RegistrationType::Primary;
    let own_key = manager
        .store()
        .aci_protocol_store()
        .get_identity_key_pair()
        .await
        .ok()
        .map(|kp| hex::encode(kp.identity_key().serialize()));
    {
        let mut db = core.db.borrow_mut();
        let _ = db.set_self_aci(&aci);
        let _ = db.kv_set("number", &number);
        let _ = db.kv_set("device_id", &device_id.to_string());
        let _ = db.kv_set("primary", if primary { "1" } else { "0" });
        if let Some(k) = own_key {
            let _ = db.kv_set("identity_key", &k);
        }
        let _ = db.ensure_thread("n:self", "self", "");
        let _ = db.kv_set("state", "registered");
    }
    *core.manager.borrow_mut() = Some(manager);
    crate::presage_ext::prune_message_store(core).await;
    core.emit_account_state();
    crate::groups::sync_all_from_store(core).await;
    crate::profile::sync_contacts_from_store(core).await;
}

// ---------------------------------------------------------------------------------------------------- linking

pub async fn link_secondary(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    if core.manager.borrow().is_some() {
        bail!("already_registered");
    }
    let device_name = cmd["device_name"].as_str().filter(|s| !s.is_empty()).unwrap_or("Sigmo").to_owned();
    if let Some(prev) = core.linking.borrow_mut().take() {
        prev.abort();
    }
    set_state(core, "linking");

    let (tx, rx) = oneshot::channel();
    let store = core.store.clone();
    let servers = core.config.servers;
    let task = tokio::task::spawn_local(async move {
        Manager::<SqliteStore, Linking>::link_secondary_device(store, servers, device_name, tx).await
    });
    *core.linking.borrow_mut() = Some(task.abort_handle());

    let emit = core.emit.clone();
    tokio::task::spawn_local(async move {
        if let Ok(url) = rx.await {
            emit.emit("provisioning_url", json!({"url": url.to_string()}));
        }
    });

    let res = task.await;
    core.linking.borrow_mut().take();
    match res {
        Ok(Ok(mut manager)) => {
            info!("linked as secondary device");
            if let Err(e) = manager.request_contacts().await {
                warn!(error = %e, "contact sync request failed");
            }
            activate(core, manager).await;
            Ok(json!({}))
        }
        Ok(Err(e)) => {
            set_state(core, "unregistered");
            Err(anyhow!("linking failed: {e}"))
        }
        Err(_) => {
            set_state(core, "unregistered");
            Err(anyhow!("cancelled"))
        }
    }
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
        RegistrationSession { phone: phone.clone(), session_id: meta.id.clone(), password, ws },
        Some(meta),
    ))
}

pub async fn register_primary(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    if core.manager.borrow().is_some() {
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

    // One retry with a fresh session when the server forgot ours.
    for attempt in 0..2 {
        let (mut session, created) = session_for(core, &phone).await?;
        let result = request_code(&mut session, created, captcha.as_deref(), voice).await;
        match result {
            Err(RegError::SessionGone) if attempt == 0 => continue,
            other => {
                let keep = !matches!(other, Err(RegError::SessionGone));
                if keep {
                    *core.registration.borrow_mut() = Some(session);
                }
                return match other {
                    Ok(meta) => {
                        let mut info = session_info(&meta);
                        info["transport"] = json!(if voice { "voice" } else { "sms" });
                        let v = emit_step(core, "code_sent", info);
                        if let Some(n) = meta.next_call {
                            emit_step(core, "voice_available", json!({"in_seconds": n}));
                        }
                        Ok(v)
                    }
                    Err(RegError::Captcha) => Ok(emit_step(core, "captcha_required", json!({}))),
                    Err(RegError::VoiceLater(n)) => Ok(emit_step(core, "voice_available", json!({"in_seconds": n}))),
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
                };
            }
        }
    }
    unreachable!("loop returns")
}

enum RegError {
    Captcha,
    VoiceLater(i32),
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
                .map_err(map_service_error)?,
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
    s.ws.request_verification_code(&s.session_id, USER_AGENT, transport)
        .await
        .map_err(|e| match e {
            ServiceError::InvalidTransportMode(m) | ServiceError::RegistrationSessionConflict(m) if voice => {
                match m.next_call {
                    Some(n) => RegError::VoiceLater(n),
                    None if m.captcha_required() => RegError::Captcha,
                    None => RegError::Failed("voice call not available".into(), session_info(&m)),
                }
            }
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
            *core.registration.borrow_mut() = Some(session);
            emit_step(
                core,
                "pin_required",
                json!({"message": "registration lock is set; restoring it is not supported yet",
                       "time_remaining": lock.time_remaining}),
            );
            bail!("registration_lock");
        }
        Err(e) => {
            *core.registration.borrow_mut() = Some(session);
            emit_step(core, "failed", json!({"message": e.to_string()}));
            return Err(e.into());
        }
    };
    if cmd["pin"].as_str().is_some_and(|p| !p.is_empty()) {
        warn!("PIN given at registration; SVR2 backup is not supported yet, ignoring");
    }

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
    activate(core, manager).await;
    Ok(json!({"aci": aci.to_string()}))
}

pub async fn set_pin(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> {
    // Needs an SVR2 client (master key backup) and a registration lock token derived from it.
    bail!("not_supported: Signal PIN (SVR2) is not implemented yet")
}

// ------------------------------------------------------------------------------------------------- devices

pub async fn devices(core: &Rc<Core>) -> Result<Value> {
    let manager = core.manager()?;
    let list = manager.devices().await?;
    let own = u32::from(manager.device_id());
    let devices: Vec<Value> = list
        .into_iter()
        .map(|d| {
            let id = u32::from(d.id);
            json!({
                "id": id,
                "name": d.name.unwrap_or_default(),
                "created": d.created_at.timestamp_millis(),
                "last_seen": d.last_seen.timestamp_millis(),
                "this_device": id == own,
            })
        })
        .collect();
    Ok(json!({"devices": devices}))
}

pub async fn unlink_device(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let manager = core.manager()?;
    let id = cmd["device_id"].as_u64().ok_or_else(|| anyhow!("missing device_id"))?;
    let id = u32::try_from(id)?;
    manager.unlink_secondary(id).await?;
    Ok(json!({}))
}

/// Removes the account from this device. A linked device also unlinks itself on the server.
pub async fn logout(core: &Rc<Core>) -> Result<Value> {
    crate::receive::stop(core);
    if let Some(l) = core.linking.borrow_mut().take() {
        l.abort();
    }
    core.registration.borrow_mut().take();
    let manager = core.manager.borrow_mut().take();
    if let Some(m) = &manager {
        if m.registration_type() == RegistrationType::Secondary {
            if let Err(e) = m.unlink_self().await {
                warn!(error = %e, "unlinking this device failed");
            }
        }
    }
    let mut store = core.store.clone();
    store.clear_registration().await?;
    store.clear_contents().await?;
    core.db.borrow_mut().clear_account_data()?;
    let _ = std::fs::remove_dir_all(core.attachments_dir());
    let _ = std::fs::remove_dir_all(core.avatars_dir());
    set_state(core, "unregistered");
    core.emit_unread_total();
    Ok(json!({}))
}

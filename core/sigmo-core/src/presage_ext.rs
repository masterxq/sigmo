// SPDX-License-Identifier: AGPL-3.0-or-later
//! Small bridges around presage where its public API is too narrow.
//!
//! `RegistrationData` keeps the account password and profile key crate-private, but it is
//! (de)serializable: the store persists it as JSON. We use exactly that representation to create it after
//! our own registration flow and to read the credentials for direct libsignal-service calls over HTTP.
//! Identified requests deliberately do not open a second authenticated websocket, because the server
//! would displace the receiving connection of the same device.

use anyhow::{anyhow, Context, Result};
use base64::Engine;
use presage::libsignal_service::configuration::{ServiceConfiguration, SignalServers};
use presage::libsignal_service::groups_v2::{GroupsManager, InMemoryCredentialsCache};
use presage::libsignal_service::messagepipe::ServiceCredentials;
use presage::libsignal_service::prelude::phonenumber::PhoneNumber;
use presage::libsignal_service::push_service::{PushService, ServiceIds};
use presage::libsignal_service::utils::TryIntoE164;
use presage::libsignal_service::websocket::{self, SignalWebSocket};
use presage::libsignal_service::zkgroup::profiles::ProfileKey;
use presage::manager::{Registered, RegistrationData};
use presage::Manager;
use presage_store_sqlite::SqliteStore;
use serde_json::json;
use uuid::Uuid;

pub const USER_AGENT: &str = concat!("sigmo-rs-", env!("CARGO_PKG_VERSION"));

/// Fields of a freshly registered primary device.
pub struct NewPrimary<'a> {
    pub servers: SignalServers,
    pub phone_number: &'a PhoneNumber,
    pub aci: Uuid,
    pub pni: Uuid,
    pub password: &'a str,
    pub registration_id: u32,
    pub pni_registration_id: u32,
    pub profile_key: ProfileKey,
}

/// Builds `RegistrationData` through its serde representation.
pub fn registration_data(p: NewPrimary<'_>) -> Result<RegistrationData> {
    let v = json!({
        "signal_servers": serde_json::to_value(p.servers)?,
        "device_name": null,
        "phone_number": serde_json::to_value(p.phone_number)?,
        "uuid": p.aci,
        "pni": p.pni,
        "password": p.password,
        "device_id": null,
        "registration_id": p.registration_id,
        "pni_registration_id": p.pni_registration_id,
        "profile_key": base64::engine::general_purpose::STANDARD.encode(p.profile_key.get_bytes()),
    });
    // Deserialize from text: the profile key field only accepts borrowed strings.
    serde_json::from_str(&v.to_string()).context("cannot build registration data")
}

/// Account password of the registered device.
pub fn password(data: &RegistrationData) -> Result<String> {
    let v = serde_json::to_value(data)?;
    v["password"].as_str().map(str::to_owned).ok_or_else(|| anyhow!("no password in registration data"))
}

pub fn credentials(data: &RegistrationData) -> Result<ServiceCredentials> {
    Ok(ServiceCredentials {
        aci: Some(data.service_ids.aci),
        pni: Some(data.service_ids.pni),
        phonenumber: (&data.phone_number).try_into_e164().map_err(|_| anyhow!("invalid phone number"))?,
        password: Some(password(data)?),
        device_id: data.device_id.and_then(|d| d.try_into().ok()),
    })
}

/// HTTP push service with the account credentials.
pub fn identified_push_service(manager: &Manager<SqliteStore, Registered>) -> Result<PushService> {
    let data = manager.registration_data();
    Ok(PushService::new(data.signal_servers, Some(credentials(data)?), USER_AGENT))
}

pub async fn unidentified_websocket(servers: SignalServers) -> Result<SignalWebSocket<websocket::Unidentified>> {
    Ok(PushService::new(servers, None, USER_AGENT)
        .ws("/v1/websocket/", "/v1/keepalive", &[], None)
        .await?)
}

pub fn service_ids(manager: &Manager<SqliteStore, Registered>) -> ServiceIds {
    manager.registration_data().service_ids.clone()
}

pub async fn groups_manager(
    manager: &Manager<SqliteStore, Registered>,
) -> Result<GroupsManager<InMemoryCredentialsCache>> {
    let data = manager.registration_data();
    let config: ServiceConfiguration = data.signal_servers.into();
    Ok(GroupsManager::new(
        data.service_ids.clone(),
        identified_push_service(manager)?,
        unidentified_websocket(data.signal_servers).await?,
        InMemoryCredentialsCache::default(),
        config.zkgroup_server_public_params,
    ))
}

/// presage keeps a copy of every message it receives or sends in its own store. Sigmo has its own timeline, so
/// that copy only costs space and outlives deleted and disappearing messages. Expire timers, contacts, groups
/// and keys live in other tables and stay.
pub async fn prune_message_store(core: &crate::core::Core) {
    use presage::store::ContentsStore;
    let mut store = core.store.clone();
    if let Err(e) = store.clear_messages().await {
        tracing::warn!(error = %e, "cannot prune presage's message store");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn registration_data_roundtrip() {
        let phone = PhoneNumber::from_str("+4915112345678").unwrap();
        let aci = Uuid::new_v4();
        let data = registration_data(NewPrimary {
            servers: SignalServers::Staging,
            phone_number: &phone,
            aci,
            pni: Uuid::new_v4(),
            password: "secret-password",
            registration_id: 42,
            pni_registration_id: 43,
            profile_key: ProfileKey::create([7u8; 32]),
        })
        .unwrap();
        assert_eq!(data.service_ids.aci, aci);
        assert_eq!(data.registration_id, 42);
        assert_eq!(data.profile_key().get_bytes(), [7u8; 32]);
        assert_eq!(password(&data).unwrap(), "secret-password");
        assert_eq!(data.phone_number, phone);
        assert!(credentials(&data).unwrap().password.is_some());
    }
}

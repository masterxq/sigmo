// SPDX-License-Identifier: AGPL-3.0-or-later
//! Direct HTTP requests to the Signal service where presage and libsignal-service only offer them over the
//! authenticated websocket (which belongs to the receive loop and must not be opened twice).
//!
//! The request formats follow libsignal-service-rs (`src/websocket/profile.rs`,
//! `src/account_manager.rs`, AGPL-3.0-or-later), rebuilt on top of `PushService::request`.

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit};
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use presage::libsignal_service::configuration::{Endpoint, ServiceConfiguration, SignalServers};
use presage::libsignal_service::profile_cipher::ProfileCipher;
use presage::libsignal_service::profile_name::ProfileName;
use presage::libsignal_service::protocol::Aci;
use presage::libsignal_service::push_service::{AttachmentV2UploadAttributes, HttpAuthOverride, PushService};
use presage::libsignal_service::websocket::profile::SignalServiceProfile;
use presage::libsignal_service::zkgroup::profiles::{
    ExpiringProfileKeyCredential, ExpiringProfileKeyCredentialResponse, ProfileKey,
};
use presage::libsignal_service::zkgroup::{self, ServerPublicParams};
use presage::libsignal_service::Profile;
use rand::{CryptoRng, Rng};
use reqwest::{Method, StatusCode};
use serde::Deserialize;

use crate::presage_ext::USER_AGENT;

/// Error text for a missing profile or account.
pub const NOT_FOUND: &str = "not_found";

pub fn server_public_params(servers: SignalServers) -> ServerPublicParams {
    let config: ServiceConfiguration = servers.into();
    config.zkgroup_server_public_params
}

/// Hex form of the profile key version, as used in profile paths.
pub fn profile_key_version(key: &ProfileKey, aci: Aci) -> String {
    hex::encode(key.get_profile_key_version(aci).bytes)
}

fn check(status: StatusCode, what: &str) -> Result<()> {
    match status {
        s if s.is_success() => Ok(()),
        StatusCode::NOT_FOUND => bail!(NOT_FOUND),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => bail!("{what}: unauthorized"),
        StatusCode::TOO_MANY_REQUESTS | StatusCode::PAYLOAD_TOO_LARGE => bail!("{what}: rate_limited"),
        s => bail!("{what}: http status {}", s.as_u16()),
    }
}

async fn get_bytes(push: &PushService, endpoint: Endpoint<'_>, auth: HttpAuthOverride, what: &str) -> Result<Vec<u8>> {
    let response = push.request(Method::GET, endpoint, auth)?.send().await.context(what.to_owned())?;
    check(response.status(), what)?;
    Ok(response.bytes().await?.to_vec())
}

/// Fetches an expiring profile key credential of `aci`; needed to add someone to a group as a full member.
///
/// Same request as `SignalWebSocket::retrieve_expiring_profile_key_credential` in libsignal-service-rs
/// (`src/websocket/profile.rs`, AGPL-3.0-or-later), sent over HTTP.
pub async fn profile_key_credential<R: Rng + CryptoRng>(
    push: &PushService,
    rng: &mut R,
    aci: Aci,
    profile_key: ProfileKey,
    params: &ServerPublicParams,
) -> Result<ExpiringProfileKeyCredential> {
    #[derive(Deserialize)]
    struct CredentialProfile {
        credential: Option<String>,
    }
    let context = params.create_profile_key_credential_request_context(rng.random(), aci, profile_key);
    let request = hex::encode(zkgroup::serialize(&context.get_request()));
    let path = format!(
        "/v1/profile/{}/{}/{}?credentialType=expiringProfileKey",
        aci.service_id_string(),
        profile_key_version(&profile_key, aci),
        request
    );
    let body = get_bytes(push, Endpoint::service(path), HttpAuthOverride::NoOverride, "profile credential").await?;
    let profile: CredentialProfile = serde_json::from_slice(&body)?;
    let response = profile.credential.ok_or_else(|| anyhow!("no profile key credential in the profile"))?;
    let response = base64::engine::general_purpose::STANDARD.decode(response)?;
    let response: ExpiringProfileKeyCredentialResponse =
        zkgroup::deserialize(&response).map_err(|_| anyhow!("invalid profile key credential"))?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
    params
        .receive_expiring_profile_key_credential(&context, &response, zkgroup::Timestamp::from_epoch_seconds(now))
        .map_err(|_| anyhow!("profile key credential does not verify"))
}

/// Fetches and decrypts the versioned profile of `aci`. Bypasses presage's profile cache, which never notices
/// a changed profile under the same key.
pub async fn fetch_profile(push: &PushService, aci: Aci, key: ProfileKey) -> Result<Profile> {
    let path = format!("/v1/profile/{}/{}", aci.service_id_string(), profile_key_version(&key, aci));
    let body = get_bytes(push, Endpoint::service(path), HttpAuthOverride::NoOverride, "profile").await?;
    let encrypted: SignalServiceProfile = serde_json::from_slice(&body)?;
    ProfileCipher::new(key).decrypt(encrypted).map_err(|e| anyhow!("cannot decrypt profile: {e}"))
}

/// Downloads a file from CDN 0 (profile avatars), without credentials.
pub async fn cdn0_get(servers: SignalServers, path: &str) -> Result<Vec<u8>> {
    let push = PushService::new(servers, None, USER_AGENT);
    get_bytes(&push, Endpoint::cdn(0, path), HttpAuthOverride::Unidentified, "cdn download").await
}

/// What to do with the profile avatar when writing the profile.
pub enum AvatarWrite<'a> {
    Keep,
    Remove,
    New(&'a [u8]),
}

/// Encrypts an avatar with the profile key: AES-256-GCM, random 12 byte nonce, `nonce || ciphertext || tag`
/// (the counterpart of `ProfileCipher::decrypt_avatar`).
pub fn encrypt_avatar<R: Rng + CryptoRng>(key: &ProfileKey, plain: &[u8], rng: &mut R) -> Result<Vec<u8>> {
    let cipher = Aes256Gcm::new(&key.get_bytes().into());
    let nonce: [u8; 12] = rng.random();
    let ct = cipher.encrypt(&nonce.into(), plain).map_err(|_| anyhow!("avatar encryption failed"))?;
    let mut out = Vec::with_capacity(nonce.len() + ct.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Writes the own versioned profile (`PUT /v1/profile`) and uploads a new avatar to CDN 0.
///
/// Request body as in libsignal-service-rs `SignalWebSocket::write_profile` (`src/websocket/profile.rs`,
/// AGPL-3.0-or-later); the avatar upload, which libsignal-service leaves unimplemented, follows the
/// Signal service: the response carries an S3 form for CDN 0, the avatar is encrypted with the profile key.
pub async fn write_profile<R: Rng + CryptoRng>(
    push: &PushService,
    servers: SignalServers,
    rng: &mut R,
    aci: Aci,
    key: ProfileKey,
    name: ProfileName<&str>,
    about: &str,
    avatar: AvatarWrite<'_>,
) -> Result<()> {
    let cipher = ProfileCipher::new(key);
    let enc_name = cipher.encrypt_name(name, rng).map_err(|e| anyhow!("profile name: {e}"))?;
    let enc_about = cipher.encrypt_about(about.to_owned(), rng).map_err(|e| anyhow!("profile about: {e}"))?;
    let enc_emoji = cipher.encrypt_emoji(String::new(), rng).map_err(|e| anyhow!("profile emoji: {e}"))?;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let body = serde_json::json!({
        "version": profile_key_version(&key, aci),
        "name": b64(&enc_name),
        "about": b64(&enc_about),
        "aboutEmoji": b64(&enc_emoji),
        "avatar": !matches!(avatar, AvatarWrite::Remove),
        "sameAvatar": matches!(avatar, AvatarWrite::Keep),
        "commitment": b64(&zkgroup::serialize(&key.get_commitment(aci))),
    });
    let response = push
        .request(Method::PUT, Endpoint::service("/v1/profile"), HttpAuthOverride::NoOverride)?
        .json(&body)
        .send()
        .await
        .context("profile write")?;
    check(response.status(), "profile write")?;
    let AvatarWrite::New(plain) = avatar else { return Ok(()) };
    let form: AttachmentV2UploadAttributes = response.json().await.context("profile write: no avatar upload form")?;
    let encrypted = encrypt_avatar(&key, plain, rng)?;
    // CDN uploads carry no account credentials.
    let mut cdn = PushService::new(servers, None, USER_AGENT);
    cdn.upload_to_cdn0("", form, "file".into(), std::io::Cursor::new(encrypted)).await.context("avatar upload")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avatar_roundtrip() {
        let key = ProfileKey::create([5u8; 32]);
        let plain = b"\xff\xd8 fake jpeg \xff\xd9".to_vec();
        let enc = encrypt_avatar(&key, &plain, &mut rand::rng()).unwrap();
        assert_eq!(enc.len(), 12 + plain.len() + 16);
        assert_eq!(ProfileCipher::new(key).decrypt_avatar(&enc).unwrap(), plain);
    }

    #[test]
    fn version_is_hex() {
        let key = ProfileKey::create([1u8; 32]);
        let aci = Aci::from(uuid::Uuid::from_bytes([2u8; 16]));
        let v = profile_key_version(&key, aci);
        assert_eq!(v.len(), 64);
        // Same text as the serde (bincode) form used by libsignal-service.
        let via_serde = zkgroup::serialize(&key.get_profile_key_version(aci));
        assert_eq!(v.as_bytes(), via_serde.as_slice());
    }
}

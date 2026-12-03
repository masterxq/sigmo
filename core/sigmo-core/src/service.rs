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
use presage::libsignal_service::prelude::ProtobufMessage;
use presage::libsignal_service::proto::{ReadOperation, StorageItem, StorageItems, StorageManifest, WriteOperation};
use presage::libsignal_service::push_service::{AttachmentV2UploadAttributes, HttpAuth, HttpAuthOverride, PushService};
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

/// Whether the service still accepts the credentials of this device (`GET /v1/accounts/whoami`): `false` only
/// for 401 (the device was unlinked, the number registered again elsewhere, or the account deleted), an error for
/// every other answer and when the service could not be asked. 403 is no proof: front ends of the service answer it
/// for blocked addresses, which the device can leave by changing networks.
pub async fn credentials_valid(push: &PushService) -> Result<bool> {
    let response = push
        .request(Method::GET, Endpoint::service("/v1/accounts/whoami"), HttpAuthOverride::NoOverride)?
        .send()
        .await
        .context("whoami")?;
    whoami_answer(response.status())
}

pub(crate) fn whoami_answer(status: StatusCode) -> Result<bool> {
    match status {
        StatusCode::UNAUTHORIZED => Ok(false),
        status => check(status, "whoami").map(|()| true),
    }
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

// ---------------------------------------------------------------------------------------------- storage service

// Endpoints as in libsignal-service-rs `StorageService` (`src/storage_service.rs`, AGPL-3.0-or-later), which
// has no write; the write follows the Signal service (`PUT /v1/storage`, 409 with the current manifest).

/// Credentials for the storage service (`GET /v1/storage/auth`), valid for about a day.
pub async fn storage_auth(push: &PushService) -> Result<HttpAuth> {
    #[derive(Deserialize)]
    struct Auth {
        username: String,
        password: String,
    }
    let body = get_bytes(push, Endpoint::service("/v1/storage/auth"), HttpAuthOverride::NoOverride, "storage auth").await?;
    let auth: Auth = serde_json::from_slice(&body)?;
    Ok(HttpAuth { username: auth.username, password: auth.password })
}

/// Answer of `storage_manifest`.
pub enum ManifestAnswer {
    /// The server has the version we know.
    Unchanged,
    /// The account has no storage service data at all.
    Absent,
    Manifest(StorageManifest),
}

/// The encrypted manifest, or `Unchanged` when the server's version is `known` (0: always the manifest).
pub async fn storage_manifest(push: &PushService, auth: &HttpAuth, known: u64) -> Result<ManifestAnswer> {
    let path = if known == 0 { "/v1/storage/manifest".to_owned() } else { format!("/v1/storage/manifest/version/{known}") };
    let response = push
        .request(Method::GET, Endpoint::storage(path), HttpAuthOverride::Identified(auth.clone()))?
        .send()
        .await
        .context("storage manifest")?;
    match response.status() {
        StatusCode::NO_CONTENT => Ok(ManifestAnswer::Unchanged),
        StatusCode::NOT_FOUND => Ok(ManifestAnswer::Absent),
        s => {
            check(s, "storage manifest")?;
            Ok(ManifestAnswer::Manifest(StorageManifest::decode(response.bytes().await?)?))
        }
    }
}

/// Encrypted items by key (`PUT /v1/storage/read`); keys the server does not have are left out.
pub async fn storage_read(push: &PushService, auth: &HttpAuth, keys: Vec<Vec<u8>>) -> Result<Vec<StorageItem>> {
    let body = ReadOperation { read_key: keys }.encode_to_vec();
    let response = push
        .request(Method::PUT, Endpoint::storage("/v1/storage/read"), HttpAuthOverride::Identified(auth.clone()))?
        .header("Content-Type", "application/x-protobuf")
        .body(body)
        .send()
        .await
        .context("storage read")?;
    check(response.status(), "storage read")?;
    Ok(StorageItems::decode(response.bytes().await?)?.items)
}

/// Writes a new manifest with its inserted and deleted items (`PUT /v1/storage`). `Some(manifest)`: another
/// device wrote first (409); nothing was written and the server's current manifest is returned.
pub async fn storage_write(push: &PushService, auth: &HttpAuth, op: WriteOperation) -> Result<Option<StorageManifest>> {
    let response = push
        .request(Method::PUT, Endpoint::storage("/v1/storage"), HttpAuthOverride::Identified(auth.clone()))?
        .header("Content-Type", "application/x-protobuf")
        .body(op.encode_to_vec())
        .send()
        .await
        .context("storage write")?;
    if response.status() == StatusCode::CONFLICT {
        let body = response.bytes().await.unwrap_or_default();
        return Ok(Some(StorageManifest::decode(body).unwrap_or_default()));
    }
    check(response.status(), "storage write")?;
    Ok(None)
}

// Group calls: the membership proof for Signal's SFU and the SFU's HTTP requests.

/// `GroupExternalCredential` of Signal's `Groups.proto`: the token that proves membership of a group to the SFU.
#[derive(Clone, PartialEq, prost::Message)]
struct GroupExternalCredential {
    #[prost(string, tag = "1")]
    token: String,
}

/// The group call token of a group (`GET /v1/groups/token` with the group's credential), as Signal Desktop's
/// `fetchMembershipProof`; RingRTC takes its bytes as membership proof.
pub async fn group_call_token(push: &PushService, auth: HttpAuth) -> Result<Vec<u8>> {
    let body = get_bytes(push, Endpoint::storage("/v1/groups/token"), HttpAuthOverride::Identified(auth), "group call token")
        .await?;
    let credential = GroupExternalCredential::decode(body.as_slice())?;
    if credential.token.is_empty() {
        bail!("group call token: empty");
    }
    Ok(credential.token.into_bytes())
}

/// The SFU of group calls. Its certificate comes from Signal's own certificate authority, which the service
/// configuration carries.
pub fn sfu_url(servers: SignalServers) -> &'static str {
    match servers {
        SignalServers::Production => "https://sfu.voip.signal.org",
        SignalServers::Staging => "https://sfu.staging.voip.signal.org",
    }
}

/// An HTTP request of the calling library (only to the SFU, with the headers RingRTC set); answers status and body.
/// Error statuses are answers too: RingRTC needs them (404: no call, 413: call full).
pub async fn sfu_request(
    servers: SignalServers,
    method: Method,
    url: &str,
    headers: &[(String, String)],
    body: Option<Vec<u8>>,
) -> Result<(u16, Vec<u8>)> {
    let url = url::Url::parse(url).context("sfu url")?;
    let sfu = url::Url::parse(sfu_url(servers))?;
    if url.scheme() != "https" || url.host_str() != sfu.host_str() {
        bail!("request of the calling library to another host than the SFU refused");
    }
    let push = PushService::new(servers, None, USER_AGENT);
    let mut request = push.request(method, Endpoint::Absolute(url), HttpAuthOverride::Unidentified)?;
    for (name, value) in headers {
        request = request.header(name.as_str(), value.as_str());
    }
    if let Some(body) = body {
        request = request.body(body);
    }
    let response = request.send().await.context("sfu request")?;
    let status = response.status().as_u16();
    Ok((status, response.bytes().await?.to_vec()))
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

    #[test]
    fn only_401_says_the_device_is_refused() {
        assert!(!whoami_answer(StatusCode::UNAUTHORIZED).unwrap());
        assert!(whoami_answer(StatusCode::OK).unwrap());
        assert!(whoami_answer(StatusCode::NO_CONTENT).unwrap());
        // No proof either way: blocked address, rate limit, server trouble, anything unexpected.
        for status in [403u16, 429, 500, 502, 503, 404, 302, 407, 418] {
            assert!(whoami_answer(StatusCode::from_u16(status).unwrap()).is_err(), "{status}");
        }
    }
}

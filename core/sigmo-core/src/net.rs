// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Signal service as the rest of the core sees it: every network operation of a registered account goes
//! through `Net`. `Net::Signal` talks to the Signal servers through presage and libsignal-service; `Net::Demo`
//! is the local stand-in of the demo mode (`crate::demo`), which never opens a connection. Everything above
//! this module (timeline, outbox, receive processing, groups, profiles) is the same code for both.

use std::rc::Rc;

use anyhow::{anyhow, Result};
use futures::future::LocalBoxFuture;
use futures::stream::LocalBoxStream;
use futures::StreamExt;
use presage::libsignal_service::content::ContentBody;
use presage::libsignal_service::groups_v2::{GroupInviteLink, GroupJoinInfo, GroupsManager};
use presage::libsignal_service::profile_cipher::ProfileCipher;
use presage::libsignal_service::profile_name::ProfileName;
use presage::libsignal_service::proto::{self, group_change::Actions, AttachmentPointer, GroupContextV2};
use presage::libsignal_service::protocol::{Aci, ServiceId};
use presage::libsignal_service::push_service::{PushService, ServiceError};
use presage::libsignal_service::sender::AttachmentSpec;
use presage::libsignal_service::zkgroup::profiles::{ExpiringProfileKeyCredential, ProfileKey};
use presage::libsignal_service::zkgroup::groups::{GroupMasterKey, GroupSecretParams};
use presage::libsignal_service::zkgroup::ServerPublicParams;
use presage::libsignal_service::Profile;
use presage::manager::{Registered, RegistrationType, SharedCredentialsCache};
use presage::model::groups::Group;
use presage::model::messages::Received;
use presage::Manager;
use presage_store_sqlite::SqliteStore;
use uuid::Uuid;

use crate::demo;
use crate::presage_ext;
use crate::service::{self, AvatarWrite, ManifestAnswer};
use crate::storage::crypto::StorageKey;

/// Connection to the service of the registered account. Clones share connections and state.
#[derive(Clone)]
pub enum Net {
    Signal(Manager<SqliteStore, Registered>),
    Demo(Rc<demo::Server>),
}

/// One device of the account (`devices`).
pub struct Device {
    pub id: u32,
    pub name: String,
    pub created: i64,
    pub last_seen: i64,
}

/// The account as registered with the service.
pub struct Account {
    pub aci: Aci,
    pub number: String,
    pub device_id: u32,
    pub primary: bool,
}

impl Net {
    pub fn account(&self) -> Account {
        match self {
            Net::Signal(m) => {
                let data = m.registration_data();
                Account {
                    aci: data.service_ids.aci(),
                    number: data.phone_number.to_string(),
                    device_id: u32::from(m.device_id()),
                    primary: m.registration_type() == RegistrationType::Primary,
                }
            }
            Net::Demo(d) => d.account(),
        }
    }

    pub fn aci(&self) -> Aci {
        match self {
            Net::Signal(m) => m.registration_data().service_ids.aci(),
            Net::Demo(d) => d.account().aci,
        }
    }

    pub fn profile_key(&self) -> ProfileKey {
        match self {
            Net::Signal(m) => m.registration_data().profile_key(),
            Net::Demo(d) => d.own_profile_key(),
        }
    }

    /// Pause between two requests of a series (profile fetches), so that the service does not limit the rate.
    pub fn request_spacing(&self) -> std::time::Duration {
        match self {
            Net::Signal(_) => std::time::Duration::from_millis(300),
            Net::Demo(_) => std::time::Duration::ZERO,
        }
    }

    // ------------------------------------------------------------------------------------------- messages

    /// Sends one content to a contact or to our own other devices. `pni_signature`: the content proves that our
    /// PNI belongs to our ACI (for someone who wrote to the PNI).
    pub async fn send(&mut self, to: ServiceId, body: impl Into<ContentBody>, ts: u64, pni_signature: bool) -> Result<()> {
        match self {
            Net::Signal(m) => {
                m.send_message_with_pni_signature(to, body, ts, pni_signature).await?;
                Ok(())
            }
            Net::Demo(d) => d.send(to, body.into(), ts),
        }
    }

    /// Sends a call message to our own other devices only (`send` makes a message to ourselves a sent transcript,
    /// which only data messages have). The demo account has no other devices.
    pub async fn send_to_own_devices(&mut self, body: impl Into<ContentBody>, ts: u64) -> Result<()> {
        match self {
            Net::Signal(m) => Ok(m.send_to_own_devices(body, ts).await?),
            Net::Demo(_) => Ok(()),
        }
    }

    /// Sends one content to all members of a group.
    pub async fn send_to_group(&mut self, mk: &[u8; 32], body: impl Into<ContentBody>, ts: u64) -> Result<()> {
        match self {
            Net::Signal(m) => {
                m.send_message_to_group(mk, body, ts).await?;
                Ok(())
            }
            Net::Demo(d) => d.send_to_group(mk, body.into(), ts),
        }
    }

    pub async fn upload_attachments(&self, specs: Vec<(AttachmentSpec, Vec<u8>)>) -> Result<Vec<AttachmentPointer>> {
        match self {
            Net::Signal(m) => m
                .upload_attachments(specs)
                .await?
                .into_iter()
                .map(|r| r.map_err(|e| anyhow!("attachment upload failed: {e}")))
                .collect(),
            Net::Demo(d) => Ok(d.upload_attachments(specs)),
        }
    }

    /// Downloads a sticker pack into the store and tells our other devices about it.
    pub async fn install_sticker_pack(&mut self, id: &[u8], key: &[u8]) -> Result<()> {
        match self {
            Net::Signal(m) => m.install_sticker_pack(id, key).await.map_err(|e| anyhow!("sticker pack: {e}")),
            Net::Demo(d) => d.install_sticker_pack(id, key).await,
        }
    }

    /// Downloads and decrypts an attachment.
    pub async fn get_attachment(&self, pointer: &AttachmentPointer) -> Result<Vec<u8>> {
        match self {
            Net::Signal(m) => m.get_attachment(pointer).await.map_err(|e| anyhow!("download failed: {e}")),
            Net::Demo(d) => d.get_attachment(pointer).await,
        }
    }

    /// Opens the receive connection: queued items, `QueueEmpty`, then live items until `stop` resolves (between
    /// two items) or the connection ends.
    pub async fn receive(
        &mut self,
        stop: LocalBoxFuture<'static, ()>,
    ) -> Result<LocalBoxStream<'static, Received>> {
        match self {
            Net::Signal(m) => Ok(m.receive_messages_until(stop).await?.boxed_local()),
            Net::Demo(d) => d.receive(stop),
        }
    }

    /// Asks the server for a keepalive on the open websockets and waits for the answers; an error if the receive
    /// connection is gone.
    pub async fn keepalive(&self) -> Result<()> {
        match self {
            Net::Signal(m) => m.keepalive().await.map_err(|e| anyhow!("{e}")),
            Net::Demo(d) => d.keepalive(),
        }
    }

    /// Lets go of the account's websockets, so they close (one still in use when its user is done); the next
    /// request or `receive` opens new ones.
    pub async fn close(&self) {
        if let Net::Signal(m) = self {
            m.close_websockets().await;
        }
    }

    /// Answers the server's challenge before sending goes on.
    pub async fn submit_recaptcha(&self, token: &str, captcha: &str) -> Result<()> {
        match self {
            Net::Signal(m) => m.submit_recaptcha_challenge(token, captcha).await.map_err(|e| anyhow!("{e}")),
            Net::Demo(d) => d.submit_captcha(token),
        }
    }

    /// Short-lived TURN servers for the next call. None in the demo: both ends of a demo call are in this process.
    pub async fn turn_servers(&self) -> Result<Vec<presage::libsignal_service::websocket::calling::TurnServer>> {
        match self {
            Net::Signal(m) => m.calling_relays().await.map_err(|e| anyhow!("calling relays: {e}")),
            Net::Demo(_) => Ok(Vec::new()),
        }
    }

    // ---------------------------------------------------------------------------------------- group calls

    /// The SFU of group calls (Signal's calling server).
    pub fn sfu_url(&self) -> &'static str {
        match self {
            Net::Signal(m) => service::sfu_url(m.registration_data().signal_servers),
            // The demo plays the SFU itself (`demo::group_calls`); this address is never asked.
            Net::Demo(_) => "https://sfu.demo.invalid",
        }
    }

    /// The membership proof of the group `mk` for its group calls.
    pub async fn group_call_token(&self, mk: &[u8; 32]) -> Result<Vec<u8>> {
        match self {
            Net::Signal(m) => {
                let mut gm = m.groups_manager().await?;
                let params = GroupSecretParams::derive_from_master_key(GroupMasterKey::new(*mk));
                let auth = gm.get_authorization_for_today(&mut rand::rng(), params).await?;
                service::group_call_token(&presage_ext::identified_push_service(m)?, auth).await
            }
            Net::Demo(_) => Ok(demo::group_calls::token(mk)),
        }
    }

    /// An HTTP request of the calling library to the SFU: status and body.
    pub async fn sfu_request(
        &self,
        method: reqwest::Method,
        url: &str,
        headers: &[(String, String)],
        body: Option<Vec<u8>>,
    ) -> Result<(u16, Vec<u8>)> {
        match self {
            Net::Signal(m) => service::sfu_request(m.registration_data().signal_servers, method, url, headers, body).await,
            Net::Demo(_) => Err(anyhow!("no SFU in the demo")),
        }
    }

    // ------------------------------------------------------------------------------------------- profiles

    /// Fetches and decrypts the profile of `aci`; error `not_found` when there is none.
    pub async fn fetch_profile(&self, aci: Aci, key: ProfileKey) -> Result<Profile> {
        match self {
            Net::Signal(m) => service::fetch_profile(&presage_ext::identified_push_service(m)?, aci, key).await,
            Net::Demo(d) => d.fetch_profile(aci, key),
        }
    }

    /// Downloads and decrypts a profile avatar (`path` from the profile).
    pub async fn profile_avatar(&self, path: &str, key: ProfileKey) -> Result<Vec<u8>> {
        let encrypted = match self {
            Net::Signal(m) => service::cdn0_get(m.registration_data().signal_servers, path).await?,
            Net::Demo(d) => d.cdn_get(path)?,
        };
        ProfileCipher::new(key).decrypt_avatar(&encrypted).map_err(|e| anyhow!("cannot decrypt avatar: {e}"))
    }

    /// Writes our own profile.
    pub async fn write_profile(&self, name: ProfileName<&str>, about: &str, avatar: AvatarWrite<'_>) -> Result<()> {
        match self {
            Net::Signal(m) => {
                let data = m.registration_data();
                service::write_profile(
                    &presage_ext::identified_push_service(m)?,
                    data.signal_servers,
                    &mut rand::rng(),
                    data.service_ids.aci(),
                    data.profile_key(),
                    name,
                    about,
                    avatar,
                )
                .await
            }
            Net::Demo(d) => d.write_profile(name, about, avatar),
        }
    }

    /// The account registered for a phone number (E.164): its ACI when `known` holds it with its access key (the
    /// service tells the ACI only to who knows the profile key), else its PNI.
    pub async fn find_by_phone(&self, number: &str, known: Vec<(Aci, [u8; 16])>) -> Result<Option<ServiceId>> {
        match self {
            Net::Signal(m) => {
                let found = m
                    .clone()
                    .discover_contacts_with_access_keys([number], known)
                    .await
                    .map_err(|e| anyhow!("contact discovery: {e}"))?;
                Ok(found.into_iter().find_map(|(_, sid)| sid))
            }
            Net::Demo(d) => Ok(d.find_by_phone(number)),
        }
    }

    /// The ACI of a username.
    pub async fn find_by_username(&self, username: &str) -> Result<Option<Uuid>> {
        match self {
            Net::Signal(m) => Ok(m
                .clone()
                .lookup_username(username)
                .await
                .map_err(|e| anyhow!("username lookup: {e}"))?
                .map(Uuid::from)),
            Net::Demo(d) => Ok(d.find_by_username(username)),
        }
    }

    // ------------------------------------------------------------------------------------------- account

    pub async fn devices(&self) -> Result<Vec<Device>> {
        match self {
            Net::Signal(m) => Ok(m
                .devices()
                .await?
                .into_iter()
                .map(|d| Device {
                    id: u32::from(d.id),
                    name: d.name.unwrap_or_default(),
                    created: d.created_at.timestamp_millis(),
                    last_seen: d.last_seen.timestamp_millis(),
                })
                .collect()),
            Net::Demo(d) => Ok(d.devices()),
        }
    }

    /// Whether the service still accepts this device: `false` when it refuses the credentials (401: unlinked from
    /// the account, the number registered elsewhere); an error for any other answer or no answer.
    pub async fn authorized(&self) -> Result<bool> {
        match self {
            Net::Signal(m) => service::credentials_valid(&presage_ext::identified_push_service(m)?).await,
            Net::Demo(d) => d.authorized(),
        }
    }

    /// A complete contact sync to our other devices.
    pub async fn send_contacts_sync(&self, contacts: Vec<presage::libsignal_service::sender::ContactDetails>) -> Result<()> {
        match self {
            Net::Signal(m) => Ok(m.send_contacts_sync(contacts).await?),
            Net::Demo(_) => Ok(()),
        }
    }

    /// As the primary device, links the new device whose QR code shows `url` (`sgnl://linkdevice?uuid=…&pub_key=…`).
    pub async fn link_device(&mut self, url: &str) -> Result<()> {
        let url = url::Url::parse(url).map_err(|_| anyhow::anyhow!("invalid_link"))?;
        match self {
            Net::Signal(m) => Ok(m.link_secondary(url).await?),
            Net::Demo(d) => d.link_device(),
        }
    }

    pub async fn unlink_device(&self, id: u32) -> Result<()> {
        match self {
            Net::Signal(m) => Ok(m.unlink_secondary(id).await?),
            Net::Demo(d) => d.unlink_device(id),
        }
    }

    /// A linked device removes itself from the account (logout).
    pub async fn unlink_self(&self) -> Result<()> {
        match self {
            Net::Signal(m) if m.registration_type() == RegistrationType::Secondary => Ok(m.unlink_self().await?),
            _ => Ok(()),
        }
    }

    // ------------------------------------------------------------------------------------ storage service

    /// The storage service of the account (authenticated once per call).
    pub async fn storage(&self) -> Result<Storage> {
        match self {
            Net::Signal(m) => {
                let push = presage_ext::identified_push_service(m)?;
                let auth = service::storage_auth(&push).await?;
                Ok(Storage::Signal { push, auth })
            }
            Net::Demo(d) => Ok(Storage::Demo(d.clone())),
        }
    }

    /// Candidates for the storage service key, most likely first: derived from the account entropy pool (which a
    /// key sync from the primary device updates), then from the master key received when linking.
    pub async fn storage_keys(&self, store: &SqliteStore) -> Result<Vec<StorageKey>> {
        use presage::store::StateStore;
        if let Net::Demo(d) = self {
            return Ok(vec![d.storage_key()]);
        }
        let mut keys = Vec::new();
        if let Some(aep) = store.fetch_account_entropy_pool().await? {
            keys.push(StorageKey::from_master_key(&aep.derive_svr_key()));
        }
        if let Some(mk) = store.fetch_master_key().await? {
            let key = StorageKey::from_master_key(&mk.inner);
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        if keys.is_empty() {
            return Err(anyhow!("no master key for the storage service"));
        }
        Ok(keys)
    }

    // ------------------------------------------------------------------------------------------- groups

    /// The group server.
    pub async fn groups(&self) -> Result<Groups> {
        match self {
            Net::Signal(m) => Ok(Groups::Signal {
                gm: Box::new(m.groups_manager().await?),
                push: presage_ext::identified_push_service(m)?,
                params: service::server_public_params(m.registration_data().signal_servers),
            }),
            Net::Demo(d) => Ok(Groups::Demo(d.clone())),
        }
    }

    /// Downloads and decrypts the avatar of a group at `revision`.
    pub async fn group_avatar(&self, mk: &[u8; 32], revision: u32) -> Result<Option<Vec<u8>>> {
        match self {
            Net::Signal(m) => {
                let context = GroupContextV2 { master_key: Some(mk.to_vec()), revision: Some(revision), group_change: None };
                Ok(m.clone().retrieve_group_avatar(context).await?)
            }
            Net::Demo(d) => Ok(d.group_avatar(mk)),
        }
    }
}

/// The group server of the account.
pub enum Groups {
    Signal { gm: Box<GroupsManager<SharedCredentialsCache>>, push: PushService, params: ServerPublicParams },
    Demo(Rc<demo::Server>),
}

impl Groups {
    pub fn params(&self) -> ServerPublicParams {
        match self {
            Groups::Signal { params, .. } => params.clone(),
            Groups::Demo(d) => d.server_public_params(),
        }
    }

    /// An expiring profile key credential of `aci`, needed to add someone as a full member.
    pub async fn profile_key_credential(&self, aci: Aci, key: ProfileKey) -> Result<ExpiringProfileKeyCredential> {
        match self {
            Groups::Signal { push, params, .. } => {
                service::profile_key_credential(push, &mut rand::rng(), aci, key, params).await
            }
            Groups::Demo(d) => d.profile_key_credential(aci, key),
        }
    }

    /// Uploads an encrypted group avatar; returns its key.
    pub async fn upload_avatar(&mut self, mk: &[u8; 32], bytes: &[u8]) -> Result<String, ServiceError> {
        match self {
            Groups::Signal { gm, .. } => gm.upload_avatar(&mut rand::rng(), mk, bytes).await,
            Groups::Demo(d) => Ok(d.upload_group_avatar(mk, bytes)),
        }
    }

    /// Creates a group; returns its state when the server answered with it.
    pub async fn create(&mut self, mk: &[u8; 32], group: proto::Group) -> Result<Option<Group>> {
        match self {
            Groups::Signal { gm, .. } => {
                let response = gm.create_group(&mut rand::rng(), mk, group).await.map_err(crate::groups::group_error)?;
                Ok(match response.group {
                    Some(g) => Some(presage::libsignal_service::groups_v2::decrypt_group(mk, g)?.into()),
                    None => None,
                })
            }
            Groups::Demo(d) => Ok(Some(d.create_group(mk, group)?)),
        }
    }

    /// Applies a change; returns the server-signed change for the members.
    pub async fn modify(&mut self, mk: &[u8; 32], actions: Actions) -> Result<proto::GroupChange, ServiceError> {
        match self {
            Groups::Signal { gm, .. } => gm.modify_group(&mut rand::rng(), mk, actions).await,
            Groups::Demo(d) => d.modify_group(mk, actions),
        }
    }

    /// What the holder of an invite link sees of a group before joining.
    pub async fn join_info(&mut self, link: &GroupInviteLink) -> Result<GroupJoinInfo, ServiceError> {
        match self {
            Groups::Signal { gm, .. } => gm.group_join_info(&mut rand::rng(), link).await,
            Groups::Demo(d) => d.group_join_info(link),
        }
    }

    /// A change of a non-member through the invite link (joining, asking to join, withdrawing the request);
    /// returns the server-signed change.
    pub async fn modify_from_link(
        &mut self,
        link: &GroupInviteLink,
        actions: Actions,
    ) -> Result<proto::GroupChange, ServiceError> {
        match self {
            Groups::Signal { gm, .. } => gm.modify_group_from_invite_link(&mut rand::rng(), link, actions).await,
            Groups::Demo(d) => d.modify_group_from_link(link, actions),
        }
    }

    /// Downloads and decrypts a group avatar by its key (from the join info, before we are a member).
    pub async fn avatar(&mut self, mk: &[u8; 32], key: &str) -> Result<Option<Vec<u8>>> {
        match self {
            Groups::Signal { gm, .. } => {
                let params = GroupSecretParams::derive_from_master_key(GroupMasterKey::new(*mk));
                Ok(gm.retrieve_avatar(key, params).await?)
            }
            Groups::Demo(d) => Ok(d.cdn_get(key).ok()),
        }
    }

    /// The current state of a group.
    pub async fn fetch(&mut self, mk: &[u8; 32]) -> Result<Group> {
        match self {
            Groups::Signal { gm, .. } => {
                let encrypted =
                    gm.fetch_encrypted_group(&mut rand::rng(), mk).await.map_err(crate::groups::group_error)?;
                Ok(presage::libsignal_service::groups_v2::decrypt_group(mk, encrypted)?.into())
            }
            Groups::Demo(d) => d.fetch_group(mk),
        }
    }
}

/// The storage service of the account: encrypted records shared by all devices, under a versioned manifest.
pub enum Storage {
    Signal { push: PushService, auth: presage::libsignal_service::push_service::HttpAuth },
    Demo(Rc<demo::Server>),
}

impl Storage {
    /// The encrypted manifest, or `Unchanged` when the server has version `known` (0: always the manifest).
    pub async fn manifest(&self, known: u64) -> Result<ManifestAnswer> {
        match self {
            Storage::Signal { push, auth } => service::storage_manifest(push, auth, known).await,
            Storage::Demo(d) => Ok(d.storage_manifest(known)),
        }
    }

    /// Encrypted items by key; keys the server does not have are left out.
    pub async fn read(&self, keys: Vec<Vec<u8>>) -> Result<Vec<proto::StorageItem>> {
        match self {
            Storage::Signal { push, auth } => service::storage_read(push, auth, keys).await,
            Storage::Demo(d) => Ok(d.storage_read(&keys)),
        }
    }

    /// Writes a new manifest version; `Some(manifest)` when another device wrote first (nothing was written).
    pub async fn write(&self, op: proto::WriteOperation) -> Result<Option<proto::StorageManifest>> {
        match self {
            Storage::Signal { push, auth } => service::storage_write(push, auth, op).await,
            Storage::Demo(d) => d.storage_write(op),
        }
    }
}

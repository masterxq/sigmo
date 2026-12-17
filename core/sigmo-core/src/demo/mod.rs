// SPDX-License-Identifier: AGPL-3.0-or-later
//! Demo mode: the core with a local stand-in for the Signal service, for UI development, screenshots and UI
//! tests. No account, no network: `Server` answers every request `net::Net` would send to Signal (sending,
//! receiving, attachments, profiles, groups, devices, storage service) from sample people and groups, and
//! answers messages with receipts. All other code (timeline, outbox, receive processing, group and profile
//! logic) is the one of a real account, so the demo behaves like the real core.
//!
//! The data directory of a demo core has to be empty or one of an earlier demo core (marker file), so a demo
//! never opens the data of a real account.

mod calls;
mod fixtures;
pub(crate) mod group_calls;
mod storage_service;
pub mod media;
#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use futures::channel::mpsc;
use futures::future::LocalBoxFuture;
use futures::stream::LocalBoxStream;
use futures::StreamExt;
use presage::libsignal_service::content::{Content, ContentBody, Metadata};
use presage::libsignal_service::groups_v2::{
    self as gv2, AccessRequired, GroupChange as Change, GroupInviteLink, GroupJoinInfo, GroupOperations, Role,
};
use presage::libsignal_service::prelude::ProtobufMessage;
use presage::libsignal_service::profile_name::ProfileName;
use presage::libsignal_service::proto::{
    self, attachment_pointer, group_change::Actions, receipt_message, sync_message, typing_message,
    AttachmentPointer, DataMessage, ReceiptMessage, SyncMessage, TypingMessage,
};
use presage::libsignal_service::protocol::{Aci, DeviceId, Pni, ServiceId};
use presage::libsignal_service::push_service::{ProofRequired, ServiceError};
use presage::libsignal_service::sender::AttachmentSpec;
use presage::libsignal_service::websocket::registration::RegistrationSessionMetadataResponse;
use presage::libsignal_service::zkgroup::groups::{GroupMasterKey, GroupSecretParams};
use presage::libsignal_service::zkgroup::profiles::{ExpiringProfileKeyCredential, ProfileKey};
use presage::libsignal_service::zkgroup::{ServerPublicParams, ServerSecretParams, Timestamp};
use presage::libsignal_service::Profile;
use presage::model::groups::Group;
use presage::model::messages::Received;
use presage::store::ContentsStore;
use presage_store_sqlite::SqliteStore;
use rand::Rng;
use serde_json::{json, Value};
use tracing::info;
use uuid::Uuid;

use crate::core::Core;
use crate::net::{Account, Device, Net};
use crate::service::AvatarWrite;
use crate::timeline::now_ms;

pub use fixtures::Person;

/// Marker file of a demo data directory.
pub const MARKER: &str = ".sigmo-demo";

/// Options of `start_demo` (JSON object, every field optional).
#[derive(Debug, Clone)]
pub struct Options {
    /// Start with the sample account (`state: "registered"`, default) or without one (`"unregistered"`, for
    /// linking and registration).
    pub registered: bool,
    /// Time until linking completes after the provisioning URL (`link_delay_ms`, default 8000).
    pub link_delay: Duration,
    /// Incoming messages and typing every few seconds while connected (`simulate`, default false).
    pub simulate: bool,
    /// Time between the checks that confirm the service refuses this device (`auth_recheck_ms`, default 300; with
    /// the service minutes, see `account::check_authorized`).
    pub auth_recheck: Duration,
}

impl Options {
    pub fn parse(json: &str) -> Result<Self> {
        let v: Value = if json.trim().is_empty() { json!({}) } else { serde_json::from_str(json)? };
        let registered = match v["state"].as_str() {
            None | Some("registered") => true,
            Some("unregistered") => false,
            Some(other) => bail!("unknown demo state {other}"),
        };
        Ok(Self {
            registered,
            link_delay: Duration::from_millis(v["link_delay_ms"].as_u64().unwrap_or(8000)),
            simulate: v["simulate"].as_bool().unwrap_or(false),
            auth_recheck: Duration::from_millis(v["auth_recheck_ms"].as_u64().unwrap_or(300)),
        })
    }
}

/// Accepts an empty directory or one of an earlier demo core, and marks it as demo directory.
pub fn claim_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let marker = dir.join(MARKER);
    if !marker.exists() && std::fs::read_dir(dir)?.next().is_some() {
        bail!("not a demo directory (neither empty nor marked)");
    }
    std::fs::write(marker, b"")?;
    Ok(())
}

/// The account of the demo, set when linking or registering completes (or at start).
struct DemoAccount {
    number: String,
    device_id: u32,
    primary: bool,
}

/// Local stand-in for the Signal service of the demo account.
pub struct Server {
    options: Options,
    store: SqliteStore,
    people: Vec<Person>,
    me: Aci,
    profile_key: ProfileKey,
    account: RefCell<DemoAccount>,
    own_profile: RefCell<(String, String, String, Option<Vec<u8>>)>,
    /// Files on the "CDN" by key: attachments (plain), profile avatars (encrypted), group avatars (plain).
    cdn: RefCell<HashMap<String, Vec<u8>>>,
    groups: RefCell<HashMap<[u8; 32], gv2::Group>>,
    zk: ServerSecretParams,
    devices: RefCell<Vec<Device>>,
    /// Token of the challenge the server demands before it accepts messages (`demo {action:"send_captcha"}`).
    challenge: RefCell<Option<String>>,
    /// Registration in progress.
    registration: RefCell<Option<DemoRegistration>>,
    /// The open receive connection, and what waits for the next one.
    inbox: RefCell<Option<mpsc::UnboundedSender<Received>>>,
    queued: RefCell<VecDeque<Received>>,
    simulation: Cell<usize>,
    storage: RefCell<storage_service::Storage>,
    /// Counts our requests to join per group, so that the admin's delayed answer only meets the request it was
    /// meant for (not a later one after withdrawing or a decline).
    join_requests: RefCell<HashMap<[u8; 32], u64>>,
    /// Sync messages this device sent to the account's other devices (what the phone received).
    pub(crate) own_syncs: RefCell<Vec<SyncMessage>>,
    /// The phone removed this device from the account (`demo {action:"unlink"}`); linking again ends it.
    removed: Cell<bool>,
    /// Scripted answers to the next credential checks (`demo {action:"auth_answers"}`): HTTP status codes, or
    /// `"network"` for a check that does not reach the service.
    auth_answers: RefCell<VecDeque<Value>>,
    /// The other end of calls with demo people.
    calls: calls::Peer,
    /// The SFU of group calls with demo people.
    group_calls: Rc<group_calls::Sfu>,
}

const OWN_NUMBER: &str = "+4915100000000";
const THIS_DEVICE: u32 = 3;

fn device(id: u8) -> DeviceId {
    DeviceId::try_from(id).expect("valid device id")
}

/// A registration in progress: its number, whether the captcha passed, whether an SMS was tried.
struct DemoRegistration {
    phone: String,
    passed: bool,
    sms_tried: bool,
}

/// Answer of the demo server to a code request.
pub enum DemoCode {
    Captcha,
    SmsRefused,
    /// A call is possible only after an SMS was tried; the number is the server's `next_call`.
    CallNotYet(i32),
    Sent(RegistrationSessionMetadataResponse),
}

/// Registration: German landlines (+49 not followed by 1) cannot receive SMS, like on the real server.
pub fn refuses_sms(phone: &str) -> bool {
    phone.strip_prefix("+49").is_some_and(|rest| !rest.starts_with('1'))
}

impl Server {
    pub fn new(options: Options, store: SqliteStore) -> Self {
        let f = fixtures::people();
        let zk = ServerSecretParams::generate(fixtures::seed_bytes(900));
        let account = DemoAccount { number: OWN_NUMBER.into(), device_id: THIS_DEVICE, primary: false };
        Self {
            options,
            store,
            me: f.me,
            profile_key: f.profile_key,
            people: f.people,
            account: RefCell::new(account),
            own_profile: RefCell::new(("Alex".into(), "Berger".into(), "Unterwegs mit dem Rad".into(), Some(f.avatar))),
            cdn: RefCell::new(HashMap::new()),
            groups: RefCell::new(HashMap::new()),
            zk,
            devices: RefCell::new(fixtures::devices()),
            challenge: RefCell::new(None),
            registration: RefCell::new(None),
            inbox: RefCell::new(None),
            queued: RefCell::new(VecDeque::new()),
            simulation: Cell::new(0),
            storage: RefCell::new(Default::default()),
            join_requests: RefCell::new(HashMap::new()),
            own_syncs: RefCell::new(Vec::new()),
            removed: Cell::new(false),
            auth_answers: RefCell::new(VecDeque::new()),
            calls: Default::default(),
            group_calls: Default::default(),
        }
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    pub fn account(&self) -> Account {
        let a = self.account.borrow();
        Account { aci: self.me, number: a.number.clone(), device_id: a.device_id, primary: a.primary }
    }

    pub fn own_profile_key(&self) -> ProfileKey {
        self.profile_key
    }

    pub fn me(&self) -> Aci {
        self.me
    }

    fn person(&self, aci: Uuid) -> Option<&Person> {
        self.people.iter().find(|p| Uuid::from(p.aci) == aci)
    }

    pub(crate) fn person_by_key(&self, key: &str) -> &Person {
        self.people.iter().find(|p| p.key == key).unwrap_or_else(|| panic!("no demo person {key}"))
    }

    fn put(&self, key: String, bytes: Vec<u8>) -> String {
        self.cdn.borrow_mut().insert(key.clone(), bytes);
        key
    }

    /// Puts a file on the CDN and returns its pointer, as a sender's upload would.
    pub(crate) fn attachment(&self, bytes: Vec<u8>, mime: &str, name: Option<&str>, size: (u32, u32), flags: u32) -> AttachmentPointer {
        let len = bytes.len() as u32;
        let key = self.put(format!("attachments/{}", Uuid::new_v4()), bytes);
        AttachmentPointer {
            attachment_identifier: Some(attachment_pointer::AttachmentIdentifier::CdnKey(key)),
            cdn_number: Some(3),
            content_type: Some(mime.to_owned()),
            size: Some(len),
            file_name: name.map(str::to_owned),
            width: Some(size.0).filter(|w| *w > 0),
            height: Some(size.1).filter(|h| *h > 0),
            flags: Some(flags).filter(|f| *f != 0),
            upload_timestamp: Some(now_ms() as u64),
            ..Default::default()
        }
    }

    // ---------------------------------------------------------------------------------------------- connection

    /// Delivers an item now when connected, else with the next connection (like the server's queue).
    fn push(&self, item: Received) {
        let item = match self.inbox.borrow().as_ref() {
            Some(tx) if !tx.is_closed() => match tx.unbounded_send(item) {
                Ok(()) => return,
                Err(e) => e.into_inner(),
            },
            _ => item,
        };
        self.queued.borrow_mut().push_back(item);
    }

    fn push_later(self: &Rc<Self>, delay: Duration, item: Received) {
        let me = self.clone();
        tokio::task::spawn_local(async move {
            tokio::time::sleep(delay).await;
            me.push(item);
        });
    }

    pub(crate) fn content(&self, from: Aci, from_device: u8, ts: u64, body: ContentBody) -> Content {
        use chrono::TimeZone;
        let at = |t: u64| chrono::Utc.timestamp_millis_opt(t as i64).single().unwrap_or_default();
        Content {
            metadata: Metadata {
                sender: ServiceId::Aci(from),
                destination: ServiceId::Aci(self.me),
                sender_device: device(from_device),
                pni_verified: None,
                client_timestamp: at(ts),
                server_timestamp: at(ts + 300),
                needs_receipt: from != self.me,
                unidentified_sender: from != self.me,
                was_plaintext: false,
                server_guid: None,
            },
            body,
        }
    }

    /// The server answers while a receive connection is open.
    pub fn keepalive(&self) -> Result<()> {
        if self.removed.get() || self.inbox.borrow().as_ref().is_none_or(|tx| tx.is_closed()) {
            bail!("no websocket");
        }
        Ok(())
    }

    pub fn receive(self: &Rc<Self>, stop: LocalBoxFuture<'static, ()>) -> Result<LocalBoxStream<'static, Received>> {
        if self.removed.get() {
            bail!("websocket upgrade failed");
        }
        let (tx, rx) = mpsc::unbounded();
        for item in self.queued.borrow_mut().drain(..) {
            let _ = tx.unbounded_send(item);
        }
        let _ = tx.unbounded_send(Received::QueueEmpty);
        *self.inbox.borrow_mut() = Some(tx);
        if self.options.simulate && self.simulation.replace(1) == 0 {
            tokio::task::spawn_local(simulate(self.clone()));
        }
        let server = self.clone();
        Ok(rx.then(move |item| {
            let server = server.clone();
            async move {
                fixtures::remember_profile_key(&server.store, &item).await;
                server.remember_group(&item).await;
                item
            }
        })
        .take_until(stop)
        .boxed_local())
    }

    /// What the receive path of the service does before it hands a group message out: a group it does not know
    /// yet, or a newer revision of it, is fetched into the store (presage `upsert_group`).
    async fn remember_group(&self, item: &Received) {
        let Received::Content(c) = item else { return };
        let dm = match &c.body {
            ContentBody::DataMessage(dm) => dm,
            ContentBody::SynchronizeMessage(SyncMessage { content: Some(sync_message::Content::Sent(sent)), .. }) => {
                let Some(dm) = &sent.message else { return };
                dm
            }
            _ => return,
        };
        let Some(ctx) = &dm.group_v2 else { return };
        let mk = ctx.master_key.as_deref().and_then(|k| <[u8; 32]>::try_from(k).ok());
        let (Some(mk), Some(revision)) = (mk, ctx.revision) else { return };
        if self.store.group(mk).await.ok().flatten().is_some_and(|g| g.revision >= revision) {
            return;
        }
        if let Ok(group) = self.fetch_group(&mk) {
            if let Err(e) = self.store.save_group(mk, group).await {
                tracing::warn!(error = %e, "cannot store group");
            }
        }
    }

    fn connected(&self) -> bool {
        self.inbox.borrow().as_ref().is_some_and(|tx| !tx.is_closed())
    }

    // ---------------------------------------------------------------------------------------------- sending

    fn check_challenge(&self) -> Result<()> {
        match self.challenge.borrow().as_ref() {
            Some(token) => Err(ServiceError::ProofRequiredError(ProofRequired {
                token: token.clone(),
                options: vec!["captcha".into(), "pushChallenge".into()],
            })
            .into()),
            None => Ok(()),
        }
    }

    pub fn send(self: &Rc<Self>, to: ServiceId, body: ContentBody, ts: u64) -> Result<()> {
        self.check_challenge()?;
        if to == ServiceId::Aci(self.me) {
            self.from_own_devices(&body);
            return Ok(());
        }
        let person = match to {
            ServiceId::Aci(a) => self.person(a.into()),
            ServiceId::Pni(p) => self.people.iter().find(|x| x.pni == p),
        };
        let person = person.filter(|p| p.reachable).ok_or(ServiceError::UnregisteredRecipient)?;
        if let ContentBody::CallMessage(cm) = body {
            self.calls.receive(self, person.aci, cm);
            return Ok(());
        }
        // Who was written to on the PNI proves in the answers that it belongs to the ACI.
        let via_pni = matches!(to, ServiceId::Pni(_)).then_some(person.pni);
        self.answer(person.aci, &body, ts, via_pni);
        Ok(())
    }

    pub fn send_to_group(self: &Rc<Self>, mk: &[u8; 32], body: ContentBody, ts: u64) -> Result<()> {
        self.check_challenge()?;
        let members: Vec<Aci> = {
            let groups = self.groups.borrow();
            let group = groups.get(mk).ok_or_else(|| anyhow!("permanent: unknown group"))?;
            group.members.iter().map(|m| m.aci).filter(|a| *a != self.me).collect()
        };
        for aci in members {
            if self.person(aci.into()).is_some_and(|p| p.reachable) {
                self.answer(aci, &body, ts, None);
            }
        }
        Ok(())
    }

    /// What a recipient's phone does with a message: receipts, and a reply when simulating.
    fn answer(self: &Rc<Self>, from: Aci, body: &ContentBody, ts: u64, pni: Option<Pni>) {
        let visible = match body {
            ContentBody::DataMessage(dm) => {
                dm.body.is_some() || !dm.attachments.is_empty() || dm.sticker.is_some() || dm.poll_create.is_some()
            }
            ContentBody::EditMessage(_) => true,
            _ => false,
        };
        if !visible {
            return;
        }
        let receipt = |kind: receipt_message::Type| ReceiptMessage { r#type: Some(kind.into()), timestamp: vec![ts] };
        let now = now_ms() as u64;
        let mut delivered = self.content(from, 1, now, receipt(receipt_message::Type::Delivery).into());
        delivered.metadata.pni_verified = pni;
        let read = self.content(from, 1, now + 1500, receipt(receipt_message::Type::Read).into());
        self.push_later(Duration::from_millis(600), Received::Content(Box::new(delivered)));
        self.push_later(Duration::from_millis(2000), Received::Content(Box::new(read)));
    }

    /// Requests of a linked device to the primary device: contacts, block list and settings come back.
    fn from_own_devices(self: &Rc<Self>, body: &ContentBody) {
        if let ContentBody::SynchronizeMessage(sm) = body {
            self.own_syncs.borrow_mut().push(sm.clone());
        }
        let ContentBody::SynchronizeMessage(SyncMessage { content: Some(sync_message::Content::Request(r)), .. }) = body else { return };
        if self.account.borrow().primary {
            return;
        }
        use sync_message::request::Type;
        let now = now_ms() as u64;
        let item = match r.r#type() {
            Type::Contacts => Received::Contacts { complete: true, contacts: Some(fixtures::contact_sync(&self.people)) },
            Type::Blocked => Received::Content(Box::new(self.content(self.me, 1, now, fixtures::blocked_sync(&self.people).into()))),
            Type::Configuration => Received::Content(Box::new(self.content(self.me, 1, now, fixtures::config_sync().into()))),
            _ => return,
        };
        self.push_later(Duration::from_millis(400), item);
    }

    pub fn submit_captcha(&self, token: &str) -> Result<()> {
        let mut challenge = self.challenge.borrow_mut();
        match challenge.as_deref() {
            Some(t) if t == token => {
                challenge.take();
                Ok(())
            }
            _ => bail!("no such challenge"),
        }
    }

    pub fn upload_attachments(&self, specs: Vec<(AttachmentSpec, Vec<u8>)>) -> Vec<AttachmentPointer> {
        specs
            .into_iter()
            .map(|(spec, bytes)| {
                let flags = if spec.voice_note == Some(true) { crate::receive::FLAG_VOICE_MESSAGE } else { 0 };
                let size = (spec.width.unwrap_or(0), spec.height.unwrap_or(0));
                self.attachment(bytes, &spec.content_type, spec.file_name.as_deref(), size, flags)
            })
            .collect()
    }

    /// Installs a sticker pack the demo knows (its id and key from a sticker), as the CDN download would.
    pub async fn install_sticker_pack(&self, id: &[u8], key: &[u8]) -> Result<()> {
        let pack = fixtures::sticker_pack(id).filter(|p| p.key == key).ok_or_else(|| anyhow!("sticker pack: not found"))?;
        self.store.clone().add_sticker_pack(&pack).await?;
        Ok(())
    }

    pub async fn get_attachment(&self, pointer: &AttachmentPointer) -> Result<Vec<u8>> {
        let Some(attachment_pointer::AttachmentIdentifier::CdnKey(key)) = &pointer.attachment_identifier else {
            bail!("download failed: no such attachment");
        };
        // Takes a moment, as a real download does, so the loading state shows.
        tokio::time::sleep(Duration::from_millis(150)).await;
        self.cdn_get(key).map_err(|_| anyhow!("download failed: no such attachment"))
    }

    pub fn cdn_get(&self, key: &str) -> Result<Vec<u8>> {
        self.cdn.borrow().get(key).cloned().ok_or_else(|| anyhow!(crate::service::NOT_FOUND))
    }

    // ---------------------------------------------------------------------------------------------- profiles

    pub fn fetch_profile(&self, aci: Aci, key: ProfileKey) -> Result<Profile> {
        if aci == self.me {
            let (given, family, about, avatar) = self.own_profile.borrow().clone();
            let path = avatar.map(|a| self.put(format!("profiles/{}", Uuid::new_v4()), self.encrypt(&key, &a)));
            return Ok(profile(&given, &family, &about, path));
        }
        let p = self.person(aci.into()).filter(|p| p.has_profile && p.profile_key.get_bytes() == key.get_bytes());
        let p = p.ok_or_else(|| anyhow!(crate::service::NOT_FOUND))?;
        let path = p.avatar.as_ref().map(|a| self.put(format!("profiles/{}", p.aci.service_id_string()), self.encrypt(&key, a)));
        Ok(profile(p.given, p.family, p.about, path))
    }

    fn encrypt(&self, key: &ProfileKey, plain: &[u8]) -> Vec<u8> {
        crate::service::encrypt_avatar(key, plain, &mut rand::rng()).expect("encryption in memory does not fail")
    }

    pub fn write_profile(&self, name: ProfileName<&str>, about: &str, avatar: AvatarWrite<'_>) -> Result<()> {
        let mut p = self.own_profile.borrow_mut();
        p.0 = name.given_name.to_owned();
        p.1 = name.family_name.unwrap_or_default().to_owned();
        p.2 = about.to_owned();
        match avatar {
            AvatarWrite::Keep => {}
            AvatarWrite::Remove => p.3 = None,
            AvatarWrite::New(bytes) => p.3 = Some(bytes.to_vec()),
        }
        Ok(())
    }

    /// Contact discovery: a known number finds its person by ACI, a number containing "404" nobody, any other
    /// number the sample person kept for this, a stranger to the account: by PNI only.
    pub fn find_by_phone(&self, number: &str) -> Option<ServiceId> {
        if number.contains("404") {
            return None;
        }
        match self.people.iter().find(|p| p.number == number && p.key != "paula") {
            Some(p) => Some(p.aci.into()),
            None => self.people.iter().find(|p| p.key == "paula").map(|p| p.pni.into()),
        }
    }

    pub fn find_by_username(&self, username: &str) -> Option<Uuid> {
        self.people.iter().find(|p| !p.username.is_empty() && p.username.eq_ignore_ascii_case(username)).map(|p| p.aci.into())
    }

    // ---------------------------------------------------------------------------------------------- account

    pub fn devices(&self) -> Vec<Device> {
        self.devices
            .borrow()
            .iter()
            .map(|d| Device { id: d.id, name: d.name.clone(), created: d.created, last_seen: d.last_seen })
            .collect()
    }

    /// `link_device` on the demo primary: a new device "Sigmo" appears in the list.
    pub fn link_device(&self) -> Result<()> {
        let mut devices = self.devices.borrow_mut();
        let id = devices.iter().map(|d| d.id).max().unwrap_or(1) + 1;
        devices.push(crate::net::Device { id, name: "Sigmo".into(), created: now_ms(), last_seen: now_ms() });
        Ok(())
    }

    pub fn unlink_device(&self, id: u32) -> Result<()> {
        if id == self.account.borrow().device_id {
            bail!("cannot unlink this device");
        }
        let mut devices = self.devices.borrow_mut();
        let before = devices.len();
        devices.retain(|d| d.id != id);
        if devices.len() == before {
            bail!(crate::service::NOT_FOUND);
        }
        Ok(())
    }

    /// Whether the service still accepts this device.
    pub fn authorized(&self) -> Result<bool> {
        match self.auth_answers.borrow_mut().pop_front() {
            None => Ok(!self.removed.get()),
            Some(Value::Number(n)) => {
                let status = n.as_u64().and_then(|n| u16::try_from(n).ok()).and_then(|n| reqwest::StatusCode::from_u16(n).ok());
                crate::service::whoami_answer(status.ok_or_else(|| anyhow!("bad status"))?)
            }
            Some(_) => bail!("whoami: connection failed"),
        }
    }

    /// The phone removes this device from the account: the connection closes, the service refuses it from now on.
    fn unlink_this_device(&self) {
        self.removed.set(true);
        self.inbox.borrow_mut().take();
        let own = self.account.borrow().device_id;
        self.devices.borrow_mut().retain(|d| d.id != own);
    }

    // ---------------------------------------------------------------------------------------------- groups

    pub fn server_public_params(&self) -> ServerPublicParams {
        self.zk.get_public_params()
    }

    pub fn profile_key_credential(&self, aci: Aci, key: ProfileKey) -> Result<ExpiringProfileKeyCredential> {
        let known = aci == self.me && key.get_bytes() == self.profile_key.get_bytes()
            || self.person(aci.into()).is_some_and(|p| p.reachable && p.profile_key.get_bytes() == key.get_bytes());
        if !known {
            bail!(crate::service::NOT_FOUND);
        }
        let mut rng = rand::rng();
        let public = self.zk.get_public_params();
        let context = public.create_profile_key_credential_request_context(rng.random(), aci, key);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
        let day = 24 * 60 * 60;
        let expiration = Timestamp::from_epoch_seconds((now / day + 2) * day);
        let response = self
            .zk
            .issue_expiring_profile_key_credential(rng.random(), &context.get_request(), aci, key.get_commitment(aci), expiration)
            .map_err(|_| anyhow!("cannot issue credential"))?;
        public
            .receive_expiring_profile_key_credential(&context, &response, Timestamp::from_epoch_seconds(now))
            .map_err(|_| anyhow!("credential does not verify"))
    }

    pub fn upload_group_avatar(&self, _mk: &[u8; 32], bytes: &[u8]) -> String {
        self.put(format!("groups/{}", Uuid::new_v4()), bytes.to_vec())
    }

    pub fn group_avatar(&self, mk: &[u8; 32]) -> Option<Vec<u8>> {
        let key = self.groups.borrow().get(mk)?.avatar.clone();
        self.cdn.borrow().get(&key).cloned()
    }

    pub(crate) fn add_group(&self, mk: [u8; 32], group: gv2::Group) {
        self.groups.borrow_mut().insert(mk, group);
    }

    pub fn create_group(&self, mk: &[u8; 32], group: proto::Group) -> Result<Group> {
        let group = gv2::decrypt_group(mk, group)?;
        self.groups.borrow_mut().insert(*mk, group.clone());
        Ok(group.into())
    }

    pub fn fetch_group(&self, mk: &[u8; 32]) -> Result<Group> {
        let groups = self.groups.borrow();
        let group = groups.get(mk).filter(|g| g.members.iter().any(|m| m.aci == self.me));
        Ok(group.ok_or_else(|| crate::groups::group_error(ServiceError::Unauthorized))?.clone().into())
    }

    /// Applies a change like the group server: checks membership and revision, signs (not really) and
    /// stores it.
    pub fn modify_group(&self, mk: &[u8; 32], actions: Actions) -> Result<proto::GroupChange, ServiceError> {
        let member = self.groups.borrow().get(mk).is_some_and(|g| g.members.iter().any(|m| m.aci == self.me));
        if !member {
            return Err(ServiceError::Unauthorized);
        }
        self.apply_signed(mk, self.me, actions)
    }

    /// What a link holder sees: the right password and an open link, else 403 like the server.
    pub fn group_join_info(&self, link: &GroupInviteLink) -> Result<GroupJoinInfo, ServiceError> {
        let groups = self.groups.borrow();
        let group = groups.get(&link.master_key).ok_or(ServiceError::NotFoundError)?;
        let access = group.access_control.as_ref().map_or(AccessRequired::Unsatisfiable, |a| a.add_from_invite_link);
        if group.invite_link_password.is_empty()
            || group.invite_link_password != link.password
            || !matches!(access, AccessRequired::Any | AccessRequired::Administrator)
        {
            return Err(ServiceError::Unauthorized);
        }
        Ok(GroupJoinInfo {
            title: group.title.clone(),
            description_text: group.description_text.clone(),
            avatar: group.avatar.clone(),
            member_count: group.members.len() as u32,
            add_from_invite_link: access,
            version: group.version,
            pending_admin_approval: group.members_pending_admin_approval.iter().any(|r| r.aci == self.me),
        })
    }

    /// A change of ours through the invite link: joining (open link), asking to join (approval) or withdrawing
    /// the request. Where an admin has to approve, one does a few seconds later.
    pub fn modify_group_from_link(
        self: &Rc<Self>,
        link: &GroupInviteLink,
        actions: Actions,
    ) -> Result<proto::GroupChange, ServiceError> {
        let info = self.group_join_info(link)?;
        if actions.version != info.version + 1 {
            return Err(ServiceError::UnhandledResponseCode { status: reqwest::StatusCode::CONFLICT, body: String::new() });
        }
        let joins = !actions.add_members.is_empty();
        let asks = !actions.add_members_pending_admin_approval.is_empty();
        let withdraws = !actions.delete_members_pending_admin_approval.is_empty();
        let allowed = match info.add_from_invite_link {
            AccessRequired::Any => joins && !asks,
            AccessRequired::Administrator => (asks || withdraws) && !joins,
            _ => false,
        };
        let others = actions.add_members.len() + actions.add_members_pending_admin_approval.len()
            + actions.delete_members_pending_admin_approval.len()
            != 1;
        if !allowed || others {
            return Err(ServiceError::Unauthorized);
        }
        let mk = link.master_key;
        let change = self.apply_signed(&mk, self.me, actions)?;
        if asks {
            let request = {
                let mut requests = self.join_requests.borrow_mut();
                let n = requests.entry(mk).or_insert(0);
                *n += 1;
                *n
            };
            let me = self.clone();
            tokio::task::spawn_local(async move {
                tokio::time::sleep(Duration::from_secs(4)).await;
                if me.join_requests.borrow().get(&mk) != Some(&request) {
                    return;
                }
                if let Err(e) = me.answer_join_request(&mk, true) {
                    tracing::debug!(error = %e, "demo admin did not answer");
                }
            });
        }
        Ok(change)
    }

    /// Someone asks to join a group of ours through its invite link; the admins learn about it with the next
    /// group message (here an empty one from another member), as requesters send nothing to the group.
    pub(crate) fn ask_to_join(&self, thread: &str, who: &str) -> Result<()> {
        let mk = self.group_key(thread)?;
        let person = self.person_by_key(who);
        let credential = self.profile_key_credential(person.aci, person.profile_key)?;
        let ops = GroupOperations::new(GroupSecretParams::derive_from_master_key(GroupMasterKey::new(mk)));
        let (version, other) = {
            let groups = self.groups.borrow();
            let group = groups.get(&mk).ok_or_else(|| anyhow!(crate::service::NOT_FOUND))?;
            let other = group.members.iter().map(|m| m.aci).find(|a| *a != self.me).ok_or_else(|| anyhow!("no member"))?;
            (group.version, other)
        };
        let mut actions = Actions { version: version + 1, ..Default::default() };
        actions.add_members_pending_admin_approval.push(ops.build_request_to_join_action(&credential, &self.zk.get_public_params()));
        self.apply_signed(&mk, person.aci, actions)?;
        let ts = now_ms() as u64;
        let dm = DataMessage { group_v2: Some(self.group_context(&mk)), timestamp: Some(ts), ..Default::default() };
        self.push(Received::Content(Box::new(self.content(other, 1, ts, dm.into()))));
        Ok(())
    }

    /// The master key of a group of the demo service by its thread id.
    pub(crate) fn group_key(&self, thread: &str) -> Result<[u8; 32]> {
        self.groups
            .borrow()
            .keys()
            .find(|mk| crate::ids::group_thread(mk) == thread)
            .copied()
            .ok_or_else(|| anyhow!(crate::service::NOT_FOUND))
    }

    /// An admin of the group answers our request to join; the change reaches us like a real one.
    pub(crate) fn answer_join_request(&self, mk: &[u8; 32], approve: bool) -> Result<()> {
        let (admin, waiting, version) = {
            let groups = self.groups.borrow();
            let group = groups.get(mk).ok_or_else(|| anyhow!("unknown group"))?;
            let admin = group.members.iter().find(|m| m.role == Role::Administrator).map(|m| m.aci);
            let waiting = group.members_pending_admin_approval.iter().any(|r| r.aci == self.me);
            (admin.ok_or_else(|| anyhow!("no admin"))?, waiting, group.version)
        };
        if !waiting {
            return Ok(());
        }
        let ops = GroupOperations::new(GroupSecretParams::derive_from_master_key(GroupMasterKey::new(*mk)));
        let mut actions = Actions { version: version + 1, ..Default::default() };
        if approve {
            actions.promote_members_pending_admin_approval.push(ops.build_promote_requesting_member_action(self.me, Role::Default)?);
        } else {
            actions.delete_members_pending_admin_approval.push(ops.build_remove_requesting_member_action(self.me)?);
        }
        let change = self.apply_signed(mk, admin, actions)?;
        let revision = version + 1;
        let ts = now_ms() as u64;
        let dm = DataMessage {
            group_v2: Some(proto::GroupContextV2 {
                master_key: Some(mk.to_vec()),
                revision: Some(revision),
                group_change: Some(change.encode_to_vec()),
            }),
            timestamp: Some(ts),
            ..Default::default()
        };
        self.push(Received::Content(Box::new(self.content(admin, 1, ts, dm.into()))));
        Ok(())
    }

    /// Applies a change of `editor` like the group server: checks the revision, signs (not really) and stores it.
    fn apply_signed(&self, mk: &[u8; 32], editor: Aci, mut actions: Actions) -> Result<proto::GroupChange, ServiceError> {
        let mut groups = self.groups.borrow_mut();
        let group = groups.get_mut(mk).ok_or(ServiceError::NotFoundError)?;
        if actions.version != group.version + 1 {
            return Err(ServiceError::UnhandledResponseCode { status: reqwest::StatusCode::CONFLICT, body: String::new() });
        }
        let params = GroupSecretParams::derive_from_master_key(GroupMasterKey::new(*mk));
        actions.source_user_id = presage::libsignal_service::zkgroup::serialize(&params.encrypt_service_id(ServiceId::Aci(editor)));
        actions.group_id = params.get_group_identifier().to_vec();
        let change = proto::GroupChange { actions: actions.encode_to_vec(), server_signature: vec![], change_epoch: 0 };
        let decoded = GroupOperations::new(params).decrypt_group_change(change.clone()).map_err(|_| ServiceError::GroupsV2Error)?;
        apply_changes(group, decoded.changes);
        group.version += 1;
        Ok(change)
    }

    // ---------------------------------------------------------------------------------------------- registration

    /// `register_primary`: without a captcha the server asks for one; then a code is "sent". Like the real server,
    /// landlines refuse SMS, and a call is refused until an SMS was tried.
    pub fn request_code(&self, phone: &str, captcha: Option<&str>, voice: bool) -> DemoCode {
        let mut reg = self.registration.borrow_mut();
        let same = reg.as_ref().filter(|r| r.phone == phone);
        let passed = captcha.is_some() || same.is_some_and(|r| r.passed);
        let sms_tried = same.is_some_and(|r| r.sms_tried);
        let landline = refuses_sms(phone);
        let code = match (passed, voice) {
            (false, _) => DemoCode::Captcha,
            (true, false) if landline => DemoCode::SmsRefused,
            (true, true) if !sms_tried => DemoCode::CallNotYet(60),
            (true, _) => DemoCode::Sent(RegistrationSessionMetadataResponse {
                id: "demo".into(),
                next_sms: Some(60),
                next_call: Some(60),
                next_verification_attempt: Some(0),
                allowed_to_request_code: true,
                requested_information: Vec::new(),
                verified: false,
            }),
        };
        *reg = Some(DemoRegistration { phone: phone.to_owned(), passed, sms_tried: sms_tried || (passed && !voice) });
        code
    }

    /// Whether a code was requested by SMS in the registration of `phone` (refused or not).
    pub fn sms_tried(&self, phone: &str) -> bool {
        self.registration.borrow().as_ref().is_some_and(|r| r.phone == phone && r.sms_tried)
    }

    /// `confirm_code`: six digits pass, a code starting with 9 hits a registration lock.
    pub fn confirm_code(&self, code: &str) -> Result<(), &'static str> {
        let reg = self.registration.borrow();
        let Some(DemoRegistration { phone, passed: true, .. }) = reg.as_ref() else { return Err("no_registration_session") };
        if code.len() != 6 {
            return Err("wrong_code");
        }
        if code.starts_with('9') {
            return Err("registration_lock");
        }
        *self.account.borrow_mut() = DemoAccount { number: phone.clone(), device_id: 1, primary: true };
        Ok(())
    }

    /// Linking completed: the demo account as a linked device.
    pub fn linked(&self) {
        self.removed.set(false);
        let mut devices = self.devices.borrow_mut();
        if !devices.iter().any(|d| d.id == THIS_DEVICE) {
            devices.push(Device { id: THIS_DEVICE, name: "Sigmo".into(), created: now_ms(), last_seen: now_ms() });
        }
        drop(devices);
        *self.account.borrow_mut() = DemoAccount { number: OWN_NUMBER.into(), device_id: THIS_DEVICE, primary: false };
    }

    // ---------------------------------------------------------------------------------------------- events

    /// A person of a thread: the contact, or the first other member of a group.
    fn sender_of(&self, thread: &str) -> Result<(Aci, Option<[u8; 32]>)> {
        match crate::ids::parse_thread(thread)? {
            crate::ids::ThreadRef::Contact(sid) => {
                Ok((self.person(sid.raw_uuid()).ok_or_else(|| anyhow!(crate::service::NOT_FOUND))?.aci, None))
            }
            crate::ids::ThreadRef::Group(_) => {
                let mk = self.group_key(thread)?;
                let groups = self.groups.borrow();
                let g = groups.get(&mk).ok_or_else(|| anyhow!(crate::service::NOT_FOUND))?;
                let aci = g.members.iter().map(|m| m.aci).find(|a| *a != self.me).ok_or_else(|| anyhow!("no member"))?;
                Ok((aci, Some(mk)))
            }
            crate::ids::ThreadRef::SelfNote => bail!("not for the note to self"),
        }
    }

    pub(crate) fn group_context(&self, mk: &[u8; 32]) -> proto::GroupContextV2 {
        let revision = self.groups.borrow().get(mk).map(|g| g.version).unwrap_or(0);
        proto::GroupContextV2 { master_key: Some(mk.to_vec()), revision: Some(revision), group_change: None }
    }

    /// A text from a person of `thread`, delivered like a real incoming message.
    /// A text from a member of `thread`, or from the person `from` (a demo person's key, member or not).
    pub fn incoming_text(&self, thread: &str, body: &str, from: Option<&str>) -> Result<()> {
        let (member, mk) = self.sender_of(thread)?;
        let from = from.map_or(member, |key| self.person_by_key(key).aci);
        let ts = now_ms() as u64;
        let profile_key = self.person(from.into()).map(|p| p.profile_key.get_bytes().to_vec());
        let dm = DataMessage {
            body: Some(body.to_owned()),
            timestamp: Some(ts),
            profile_key,
            group_v2: mk.map(|mk| self.group_context(&mk)),
            ..Default::default()
        };
        self.push(Received::Content(Box::new(self.content(from, 1, ts, dm.into()))));
        Ok(())
    }

    pub fn typing(&self, thread: &str, started: bool) -> Result<()> {
        let (from, mk) = self.sender_of(thread)?;
        let ts = now_ms() as u64;
        let action = if started { typing_message::Action::Started } else { typing_message::Action::Stopped };
        let tm = TypingMessage { timestamp: Some(ts), action: Some(action.into()), group_id: mk.map(|mk| hex::decode(crate::ids::group_id_hex(&mk)).unwrap_or_default()) };
        self.push(Received::Content(Box::new(self.content(from, 1, ts, tm.into()))));
        Ok(())
    }
}

fn profile(given: &str, family: &str, about: &str, avatar: Option<String>) -> Profile {
    Profile {
        name: (!given.is_empty()).then(|| ProfileName {
            given_name: given.to_owned(),
            family_name: Some(family.to_owned()).filter(|f| !f.is_empty()),
        }),
        about: Some(about.to_owned()).filter(|a| !a.is_empty()),
        about_emoji: None,
        avatar,
        unrestricted_unidentified_access: false,
    }
}

/// Applies decrypted group changes to the stored group state.
fn apply_changes(group: &mut gv2::Group, changes: Vec<Change>) {
    for change in changes {
        match change {
            Change::NewMember(m) => {
                group.members_pending_profile_key.retain(|p| p.address != ServiceId::Aci(m.aci));
                group.members.retain(|x| x.aci != m.aci);
                group.members.push(m);
            }
            Change::DeleteMember(aci) => group.members.retain(|m| m.aci != aci),
            Change::ModifyMemberRole { aci, role } => {
                group.members.iter_mut().filter(|m| m.aci == aci).for_each(|m| m.role = role);
            }
            Change::ModifyMemberProfileKey { aci, profile_key } => {
                group.members.iter_mut().filter(|m| m.aci == aci).for_each(|m| m.profile_key = profile_key);
            }
            Change::NewPendingMember(p) => group.members_pending_profile_key.push(p),
            Change::DeletePendingMember(sid) => group.members_pending_profile_key.retain(|p| p.address != sid),
            Change::NewRequestingMember(r) => {
                group.members_pending_admin_approval.retain(|x| x.aci != r.aci);
                group.members_pending_admin_approval.push(r);
            }
            Change::DeleteRequestingMember(aci) => group.members_pending_admin_approval.retain(|r| r.aci != aci),
            Change::PromoteRequestingMember { aci, role } => {
                let requests = &mut group.members_pending_admin_approval;
                if let Some(pos) = requests.iter().position(|r| r.aci == aci) {
                    let r = requests.remove(pos);
                    group.members.push(gv2::Member {
                        aci,
                        role,
                        profile_key: r.profile_key,
                        joined_at_version: group.version + 1,
                        label: None,
                        label_emoji: None,
                    });
                }
            }
            Change::Title(t) => group.title = t,
            Change::Avatar(a) => group.avatar = a,
            Change::Timer(t) => group.disappearing_messages_timer = t,
            Change::Description(d) => group.description_text = d,
            Change::AnnouncementOnly(a) => group.announcements_only = a,
            _ => {}
        }
    }
}

/// Every few seconds while connected: someone types, then writes.
async fn simulate(server: Rc<Server>) {
    const LINES: [&str; 6] = [
        "Bin gleich da 🚲",
        "Hast du kurz Zeit?",
        "Das klingt gut!",
        "Ich schick dir nachher die Fotos",
        "Danke dir 🙏",
        "Morgen um zehn?",
    ];
    let threads = fixtures::simulation_threads(&server);
    loop {
        tokio::time::sleep(Duration::from_secs(9)).await;
        if !server.connected() || threads.is_empty() {
            continue;
        }
        let n = server.simulation.get();
        server.simulation.set(n + 1);
        let thread = &threads[n % threads.len()];
        let _ = server.typing(thread, true);
        tokio::time::sleep(Duration::from_secs(3)).await;
        let _ = server.incoming_text(thread, LINES[n % LINES.len()], None);
    }
}

// -------------------------------------------------------------------------------------------- core side

/// Called when the demo account becomes active: fills a new account with the sample history. Events are held
/// back while filling; afterwards one round of updates tells the application about everything.
pub(crate) async fn after_activate(core: &Rc<Core>, server: &Rc<Server>) {
    if core.db.borrow().kv_get("demo.filled").ok().flatten().is_some() {
        fixtures::restore_server(server);
        return;
    }
    info!("filling the demo account");
    core.emit.set_quiet(true);
    let result = fixtures::fill(core, server).await;
    core.emit.set_quiet(false);
    if let Err(e) = &result {
        tracing::warn!(error = %e, "demo data incomplete");
    }
    let _ = core.db.borrow().kv_set("demo.filled", "1");
    core.emit_account_state();
    core.emit.emit("profile_updated", json!({"profile": core.db.borrow().query(&json!({"q": "profile"})).unwrap_or(Value::Null)}));
    core.emit.emit("contacts_changed", json!({}));
    let threads = core.db.borrow().query(&json!({"q": "threads"})).unwrap_or(Value::Null);
    let archived = core.db.borrow().query(&json!({"q": "threads", "archived": true})).unwrap_or(Value::Null);
    for t in threads.as_array().into_iter().chain(archived.as_array()).flatten() {
        if let Some(id) = t["id"].as_str() {
            core.emit_thread(id);
        }
    }
    core.emit_unread_total();
}

/// Protocol state of a new demo account (before `account::activate`).
pub(crate) async fn provision(core: &Core, server: &Server) -> Result<()> {
    fixtures::provision_store(server, &mut core.store.clone()).await
}

/// The demo server of a demo core.
fn server(core: &Core) -> Result<Rc<Server>> {
    core.demo.clone().ok_or_else(|| anyhow!("unknown_command: demo"))
}

/// Linking in the demo: a provisioning URL at once, the account after `link_delay`.
pub(crate) async fn link(core: &Core, url: futures::channel::oneshot::Sender<url::Url>) -> Result<Net> {
    let server = server(core)?;
    provision(core, &server).await?;
    let _ = url.send(url::Url::parse("sgnl://linkdevice?uuid=sigmo-demo&pub_key=sigmo-demo").expect("valid url"));
    tokio::time::sleep(server.options.link_delay).await;
    server.linked();
    Ok(Net::Demo(server))
}

/// `demo {action, thread, body?, video?}`: events of the other side, only in the demo.
pub async fn command(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let server = server(core)?;
    core.require_registered()?;
    let thread = cmd["thread"].as_str().unwrap_or_default();
    match cmd["action"].as_str().unwrap_or_default() {
        "receive" => server.incoming_text(thread, cmd["body"].as_str().unwrap_or("Hallo! 👋"), cmd["from"].as_str())?,
        "typing" => server.typing(thread, cmd["started"].as_bool().unwrap_or(true))?,
        "call" => match server.sender_of(thread)? {
            (person, None) => server.calls.call(&server, person, cmd["video"].as_bool().unwrap_or(false))?,
            (_, Some(_)) => bail!("not_supported"),
        },
        "call_end" => server.calls.end()?,
        "group_call" => {
            let from = cmd["from"].as_str().map(|key| server.person_by_key(key).aci);
            let (ring, video) = (cmd["ring"].as_bool().unwrap_or(false), cmd["video"].as_bool().unwrap_or(false));
            server.demo_group_call(&group_calls::group_of(thread)?, from, ring, video)?
        }
        "group_call_end" => server.demo_group_call_end(&group_calls::group_of(thread)?)?,
        "send_captcha" => *server.challenge.borrow_mut() = Some(format!("demo-{}", Uuid::new_v4())),
        "ask_to_join" => server.ask_to_join(thread, cmd["who"].as_str().unwrap_or("paula"))?,
        "answer_join" => {
            let mk = server.group_key(thread)?;
            server.answer_join_request(&mk, cmd["approve"].as_bool().unwrap_or(true))?
        }
        "phone_state" => server.phone_state(thread, cmd["muted_until"].as_i64(), cmd["archived"].as_bool())?,
        "unlink" => server.unlink_this_device(),
        // The connection breaks (network change, server restart); the device stays accepted.
        "drop_connection" => drop(server.inbox.borrow_mut().take()),
        "auth_answers" => {
            let mut answers = server.auth_answers.borrow_mut();
            answers.extend(cmd["answers"].as_array().cloned().unwrap_or_default());
            return Ok(json!({"pending": answers.len()}));
        }
        other => bail!("unknown demo action {other}"),
    }
    Ok(json!({}))
}

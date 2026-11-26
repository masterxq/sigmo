// SPDX-License-Identifier: AGPL-3.0-or-later
//! Profile, contacts, attachments, blocking and identity verification.

use std::rc::Rc;

use anyhow::{bail, Result};
use presage::libsignal_service::proto::sync_message;
use serde_json::Value;

use crate::core::Core;

pub async fn profile_set(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn contact_lookup(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn attachment_download(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn block(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn verify_identity(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }

/// Mirrors presage's contact list (contact sync from the primary) into the timeline `contacts` table
/// (name, number) and refreshes contact thread titles. Called after start/linking and on `Received::Contacts`.
pub async fn sync_contacts_from_store(_core: &Rc<Core>) {}

/// Copies identity keys of known contacts from the presage protocol store into `contacts.identity_key`
/// (Timeline::set_identity) and emits `identity_changed {aci}` when a key changed. Called on `queue_empty`.
pub async fn refresh_identities(_core: &Rc<Core>) {}

/// A data message carried a profile key: fetch name/avatar of `aci` in the background (spawn_local, deduplicated),
/// store them (Timeline::upsert_contact profile_name, set_contact_avatar), refresh the thread title, emit events.
pub fn schedule_profile_fetch(_core: &Rc<Core>, _aci: &str) {}

/// Blocked list synced from the primary device.
pub fn apply_blocked_sync(_core: &Rc<Core>, _blocked: &sync_message::Blocked) {}

/// Starts the download of small attachments (images, voice notes) of a new message in the background.
pub fn auto_download(_core: &Rc<Core>, _message_id: i64) {}

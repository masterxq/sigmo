// SPDX-License-Identifier: AGPL-3.0-or-later
//! Profile, contacts, attachments, blocking and identity verification.

use std::rc::Rc;

use anyhow::{bail, Result};
use serde_json::Value;

use crate::core::Core;

pub async fn profile_set(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn contact_lookup(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn attachment_download(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn block(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn verify_identity(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn sync_contacts_from_store(_core: &Rc<Core>) {}

// SPDX-License-Identifier: AGPL-3.0-or-later
//! Groups v2 through libsignal-service's GroupsManager.

use std::rc::Rc;

use anyhow::{bail, Result};
use serde_json::Value;

use crate::core::Core;

pub async fn create(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn update(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn add_members(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn remove_member(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn leave(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn sync_all_from_store(_core: &Rc<Core>) {}

// SPDX-License-Identifier: AGPL-3.0-or-later
//! Outgoing actions and the persistent outgoing queue.

use std::rc::Rc;

use anyhow::{bail, Result};
use serde_json::Value;

use crate::core::Core;

macro_rules! todo_cmd {
    ($($name:ident),*) => {$(
        pub async fn $name(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
    )*};
}
todo_cmd!(send, react, edit, delete, mark_read, typing);

pub fn set_draft(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub fn thread_delete(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub fn thread_archive(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub fn thread_mute(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }

/// Sends what is queued, waiting at most a short time (used before closing a drain connection).
pub async fn flush_outbox(_core: &Rc<Core>) {}

pub async fn outbox_worker(_core: Rc<Core>) {}
pub async fn expiry_worker(_core: Rc<Core>) {}

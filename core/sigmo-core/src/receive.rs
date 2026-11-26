// SPDX-License-Identifier: AGPL-3.0-or-later
//! Receive loop and mapping of incoming content to the timeline.

use std::rc::Rc;

use anyhow::{bail, Result};
use serde_json::Value;

use crate::core::Core;

pub fn connect(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> {
    bail!("not_implemented")
}

pub fn disconnect(_core: &Rc<Core>) -> Result<Value> {
    bail!("not_implemented")
}

pub fn stop(core: &Core) {
    if let Some(h) = core.receiving.borrow_mut().take() {
        h.abort();
    }
    core.online.set(false);
}

// SPDX-License-Identifier: AGPL-3.0-or-later
//! Privacy options: read receipts, typing indicators and link previews. Stored in `kv` as `opt.*` (they survive
//! logout) and, like in other Signal clients, symmetric: who does not send read receipts or typing indicators
//! does not see those of others either.

use std::rc::Rc;

use anyhow::{bail, Result};
use presage::libsignal_service::proto::sync_message;
use rusqlite::Connection;
use serde_json::{json, Value};

use crate::core::Core;

/// Option names, their `kv` keys and defaults.
const OPTIONS: [(&str, bool); 3] = [("read_receipts", true), ("typing_indicators", true), ("link_previews", false)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub read_receipts: bool,
    pub typing_indicators: bool,
    pub link_previews: bool,
}

impl Options {
    pub fn load(conn: &Connection) -> Options {
        let get = |name: &str, default: bool| -> bool {
            conn.query_row("SELECT v FROM kv WHERE k = ?1", [format!("opt.{name}")], |r| r.get::<_, String>(0))
                .map(|v| v == "1")
                .unwrap_or(default)
        };
        Options {
            read_receipts: get("read_receipts", OPTIONS[0].1),
            typing_indicators: get("typing_indicators", OPTIONS[1].1),
            link_previews: get("link_previews", OPTIONS[2].1),
        }
    }

    pub fn to_json(self) -> Value {
        json!({
            "read_receipts": self.read_receipts,
            "typing_indicators": self.typing_indicators,
            "link_previews": self.link_previews,
        })
    }
}

/// Answer of the query `options`.
pub fn options_json(conn: &Connection) -> Value {
    Options::load(conn).to_json()
}

pub fn current(core: &Core) -> Options {
    Options::load(core.db.borrow().conn())
}

/// Applies the stored options to the libraries (called at start and after every change).
pub fn apply(core: &Core) {
    presage::model::previews::set_link_previews_enabled(current(core).link_previews);
}

fn store(core: &Core, changes: &[(&str, bool)]) -> Result<bool> {
    let before = current(core);
    {
        let db = core.db.borrow();
        for (name, on) in changes {
            db.kv_set(&format!("opt.{name}"), if *on { "1" } else { "0" })?;
        }
    }
    apply(core);
    Ok(before != current(core))
}

/// `set_options {read_receipts?, typing_indicators?, link_previews?}`: missing fields stay. Answers with all
/// options. On a primary device the change is synced to the linked devices.
pub async fn set_options(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let mut changes = Vec::new();
    for (name, _) in OPTIONS {
        match &cmd[name] {
            Value::Null => {}
            Value::Bool(b) => changes.push((name, *b)),
            _ => bail!("{name} must be a boolean"),
        }
    }
    let changed = store(core, &changes)?;
    let primary = core.db.borrow().kv_get("primary")?.as_deref() == Some("1");
    if changed && primary && core.manager.borrow().is_some() {
        let o = current(core);
        let payload = json!({"read_receipts": o.read_receipts, "typing_indicators": o.typing_indicators,
                             "link_previews": o.link_previews});
        core.db.borrow().outbox_push("config", "n:self", &payload, None)?;
        core.outbox_wake.notify_one();
    }
    if changed {
        core.emit.emit("options", current(core).to_json());
    }
    Ok(current(core).to_json())
}

/// Options set on the primary device (`SyncMessage.configuration`).
pub fn apply_config_sync(core: &Core, c: &sync_message::Configuration) {
    let mut changes = Vec::new();
    if let Some(v) = c.read_receipts {
        changes.push(("read_receipts", v));
    }
    if let Some(v) = c.typing_indicators {
        changes.push(("typing_indicators", v));
    }
    if let Some(v) = c.link_previews {
        changes.push(("link_previews", v));
    }
    match store(core, &changes) {
        Ok(true) => core.emit.emit("options", current(core).to_json()),
        Ok(false) => {}
        Err(e) => tracing::warn!(error = %e, "cannot store synced options"),
    }
}

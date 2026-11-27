// SPDX-License-Identifier: AGPL-3.0-or-later
//! Account options: read receipts, typing indicators, link previews and the size limit of automatic downloads.
//! Stored in `kv` as `opt.*` (they survive logout). Read receipts and typing indicators are symmetric, like in
//! other Signal clients: who does not send them does not see those of others either.

use std::rc::Rc;

use anyhow::{bail, Result};
use presage::libsignal_service::proto::sync_message;
use rusqlite::Connection;
use serde_json::{json, Value};

use crate::core::Core;

/// Switches, their `kv` keys and defaults.
const OPTIONS: [(&str, bool); 3] = [("read_receipts", true), ("typing_indicators", true), ("link_previews", false)];
/// Pictures, stickers and voice notes up to this size are downloaded on arrival (0 = never).
const AUTO_DOWNLOAD_DEFAULT: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub read_receipts: bool,
    pub typing_indicators: bool,
    pub link_previews: bool,
    pub auto_download_max_bytes: u64,
}

impl Options {
    pub fn load(conn: &Connection) -> Options {
        let get = |name: &str, default: bool| -> bool {
            conn.query_row("SELECT v FROM kv WHERE k = ?1", [format!("opt.{name}")], |r| r.get::<_, String>(0))
                .map(|v| v == "1")
                .unwrap_or(default)
        };
        let auto_download_max_bytes = conn
            .query_row("SELECT v FROM kv WHERE k = 'opt.auto_download_max_bytes'", [], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(AUTO_DOWNLOAD_DEFAULT);
        Options {
            read_receipts: get("read_receipts", OPTIONS[0].1),
            typing_indicators: get("typing_indicators", OPTIONS[1].1),
            link_previews: get("link_previews", OPTIONS[2].1),
            auto_download_max_bytes,
        }
    }

    pub fn to_json(self) -> Value {
        json!({
            "read_receipts": self.read_receipts,
            "typing_indicators": self.typing_indicators,
            "link_previews": self.link_previews,
            "auto_download_max_bytes": self.auto_download_max_bytes,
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

fn store(core: &Core, changes: &[(&str, String)]) -> Result<bool> {
    let before = current(core);
    {
        let db = core.db.borrow();
        for (name, v) in changes {
            db.kv_set(&format!("opt.{name}"), v)?;
        }
    }
    apply(core);
    Ok(before != current(core))
}

fn flag(on: bool) -> String {
    (if on { "1" } else { "0" }).to_owned()
}

/// `set_options {read_receipts?, typing_indicators?, link_previews?, auto_download_max_bytes?}`: missing fields
/// stay. Answers with all options. On a primary device the switches are synced to the linked devices.
pub async fn set_options(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let mut changes = Vec::new();
    for (name, _) in OPTIONS {
        match &cmd[name] {
            Value::Null => {}
            Value::Bool(b) => changes.push((name, flag(*b))),
            _ => bail!("{name} must be a boolean"),
        }
    }
    match &cmd["auto_download_max_bytes"] {
        Value::Null => {}
        v => match v.as_u64() {
            Some(n) => changes.push(("auto_download_max_bytes", n.to_string())),
            None => bail!("auto_download_max_bytes must be a number of bytes"),
        },
    }
    let changed = store(core, &changes)?;
    let primary = core.db.borrow().kv_get("primary")?.as_deref() == Some("1");
    if changed && primary && core.manager.borrow().is_some() {
        let o = current(core);
        crate::send::queue_sync(
            core,
            sync_message::Content::Configuration(sync_message::Configuration {
                read_receipts: Some(o.read_receipts),
                unidentified_delivery_indicators: None,
                typing_indicators: Some(o.typing_indicators),
                link_previews: Some(o.link_previews),
            }),
        )?;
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
        changes.push(("read_receipts", flag(v)));
    }
    if let Some(v) = c.typing_indicators {
        changes.push(("typing_indicators", flag(v)));
    }
    if let Some(v) = c.link_previews {
        changes.push(("link_previews", flag(v)));
    }
    match store(core, &changes) {
        Ok(true) => core.emit.emit("options", current(core).to_json()),
        Ok(false) => {}
        Err(e) => tracing::warn!(error = %e, "cannot store synced options"),
    }
}

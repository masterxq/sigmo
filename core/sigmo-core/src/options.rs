// SPDX-License-Identifier: AGPL-3.0-or-later
//! Account options: read receipts, typing indicators, link previews, the size limit of automatic downloads, calls
//! only through a relay, calls in muted chats. Stored in `kv` as `opt.*` (they survive logout). Read receipts and
//! typing indicators are symmetric, like in other Signal clients: who does not send them does not see those of
//! others either. Calls in muted chats is the account's setting in the storage service (`crate::storage`).

use std::rc::Rc;

use anyhow::{bail, Result};
use presage::libsignal_service::proto::sync_message;
use rusqlite::Connection;
use serde_json::{json, Value};

use crate::core::Core;

/// Switches, their `kv` keys and defaults. `calls_relay` stays on this device, like in Signal.
const OPTIONS: [(&str, bool); 4] =
    [("read_receipts", true), ("typing_indicators", true), ("link_previews", false), ("calls_relay", false)];
/// Pictures, stickers and voice notes up to this size are downloaded on arrival (0 = never).
const AUTO_DOWNLOAD_DEFAULT: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub read_receipts: bool,
    pub typing_indicators: bool,
    pub link_previews: bool,
    pub auto_download_max_bytes: u64,
    /// 1:1 calls only through a TURN server, so that the other side does not learn this device's IP address.
    pub calls_relay: bool,
    /// Calls ring in muted chats (unless the chat says otherwise).
    pub calls_when_muted: bool,
}

impl Options {
    pub fn load(conn: &Connection) -> Options {
        let value = |name: &str| crate::timeline::kv_get(conn, &format!("opt.{name}")).ok().flatten();
        let get = |name: &str, default: bool| value(name).map_or(default, |v| v == "1");
        let auto_download_max_bytes = value("auto_download_max_bytes")
            .and_then(|v| v.parse().ok())
            .unwrap_or(AUTO_DOWNLOAD_DEFAULT);
        Options {
            read_receipts: get("read_receipts", OPTIONS[0].1),
            typing_indicators: get("typing_indicators", OPTIONS[1].1),
            link_previews: get("link_previews", OPTIONS[2].1),
            auto_download_max_bytes,
            calls_relay: get("calls_relay", OPTIONS[3].1),
            calls_when_muted: crate::storage::account_calls_when_muted(conn),
        }
    }

    pub fn to_json(self) -> Value {
        json!({
            "read_receipts": self.read_receipts,
            "typing_indicators": self.typing_indicators,
            "link_previews": self.link_previews,
            "auto_download_max_bytes": self.auto_download_max_bytes,
            "calls_relay": self.calls_relay,
            "calls_when_muted": self.calls_when_muted,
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

/// `set_options {read_receipts?, typing_indicators?, link_previews?, auto_download_max_bytes?, calls_relay?,
/// calls_when_muted?}`: missing fields stay. Answers with all options. On a primary device the first three switches
/// are synced to the linked devices; `calls_when_muted` goes to the account record of the storage service.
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
    let calls_when_muted = match &cmd["calls_when_muted"] {
        Value::Null => None,
        Value::Bool(b) => Some(*b),
        _ => bail!("calls_when_muted must be a boolean"),
    };
    let before = current(core);
    store(core, &changes)?;
    if let Some(on) = calls_when_muted.filter(|on| *on != before.calls_when_muted) {
        crate::storage::set_account_calls_when_muted(core, on)?;
    }
    let after = current(core);
    let synced = |o: &Options| (o.read_receipts, o.typing_indicators, o.link_previews);
    let primary = core.db.borrow().kv_get("primary")?.as_deref() == Some("1");
    if synced(&before) != synced(&after) && primary && core.registered() {
        queue_config_sync(core)?;
    }
    if before != after {
        core.emit.emit("options", current(core).to_json());
    }
    Ok(current(core).to_json())
}

/// The settings to our other devices (the primary device's part of `SyncMessage.configuration`).
pub fn queue_config_sync(core: &Core) -> Result<()> {
    let o = current(core);
    crate::send::queue_sync(
        core,
        sync_message::Content::Configuration(sync_message::Configuration {
            read_receipts: Some(o.read_receipts),
            unidentified_delivery_indicators: None,
            typing_indicators: Some(o.typing_indicators),
            link_previews: Some(o.link_previews),
        }),
    )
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

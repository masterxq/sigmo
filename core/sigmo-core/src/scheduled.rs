// SPDX-License-Identifier: AGPL-3.0-or-later
//! Scheduled messages: kept on this device only (Signal does not share them with other devices) and turned into an
//! ordinary outgoing message (`send`) when their time comes. From then on the outgoing queue takes over, so a
//! message due while offline goes out with the next connection, but only until `LATE_LIMIT` after its time: a
//! message planned for a moment ("I'm starting work now") must not go out hours later. Later it is not sent at all
//! and counts as failed, with a note in its chat (`send_failed:too_late`); a device that is not linked (any more)
//! does the same at once (`send_failed:not_linked`). Waking the system for it is up to the platform: the event
//! `scheduled` tells it the earliest time.

use std::rc::Rc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use tracing::{info, warn};

use crate::core::Core;
use crate::send::{check_message, outgoing_files, queue_message, Release};
use crate::timeline::now_ms;

/// A message counts as due this much before its time (a wakeup may come a moment early).
const EARLY_MS: i64 = 1000;
/// Upper bound for the worker's sleep, in case a wakeup was missed (timers stand still while the system sleeps).
const MAX_SLEEP: Duration = Duration::from_secs(600);
/// How late a scheduled message may still go out, for whatever reason it is late (device asleep or off, offline,
/// the service unreachable).
pub const LATE_LIMIT_MS: i64 = 15 * 60 * 1000;

fn id_arg(cmd: &Value) -> Result<i64> {
    cmd["id"].as_i64().ok_or_else(|| anyhow!("missing id"))
}

fn time_arg(cmd: &Value) -> Result<i64> {
    let at = cmd["at"].as_i64().ok_or_else(|| anyhow!("missing at"))?;
    if at <= now_ms() {
        bail!("invalid_time");
    }
    Ok(at)
}

/// The stored form: what `send` takes, without the thread.
fn message_of(cmd: &Value, attachments: Value) -> Value {
    json!({
        "body": cmd["body"].as_str().unwrap_or_default(),
        "mentions": cmd["mentions"].as_array().cloned().unwrap_or_default(),
        "quote": if cmd["quote"]["author"].is_string() { json!({"author": cmd["quote"]["author"], "ts": cmd["quote"]["ts"]}) } else { Value::Null },
        "attachments": attachments,
    })
}

/// Tells the platform about a change: the thread whose list changed (empty at start) and the earliest time.
fn announce(core: &Core, thread: &str) {
    let next = core.db.borrow().scheduled_next().ok().flatten().unwrap_or(0);
    core.emit.emit("scheduled", json!({"thread": thread, "next": next}));
    core.scheduled_wake.notify_one();
}

/// `schedule {thread, at, body, mentions, quote, attachments}`: sends the message at `at`.
pub fn schedule(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    core.require_registered()?;
    let thread = check_message(core, cmd)?;
    let at = time_arg(cmd)?;
    let files = outgoing_files(&cmd["attachments"]);
    let id = core.db.borrow().scheduled_add(&thread, at, &message_of(cmd, json!([])))?;
    // The files are copied: what the user picked (or recorded into a temporary file) may be gone by then.
    let copied = (|| -> Result<Value> {
        let dir = core.db.borrow().scheduled_dir(id);
        std::fs::create_dir_all(&dir)?;
        let mut list = Vec::new();
        for f in &files {
            let name = std::path::Path::new(&f.path).file_name().ok_or_else(|| anyhow!("invalid attachment"))?;
            let target = dir.join(name);
            let bytes = std::fs::read(&f.path).context("cannot read attachment")?;
            crate::attachments::write_private(&target, &bytes)?;
            list.push(json!({"path": target.to_string_lossy(), "voice_note": f.voice_note}));
        }
        Ok(Value::Array(list))
    })();
    let attachments = match copied {
        Ok(a) => a,
        Err(e) => {
            core.db.borrow().scheduled_remove(id)?;
            return Err(e);
        }
    };
    core.db.borrow().scheduled_set(id, at, &message_of(cmd, attachments))?;
    info!(thread = %thread, id, at, files = files.len(), "message scheduled");
    announce(core, &thread);
    Ok(json!({"id": id}))
}

/// `schedule_update {id, at, body, mentions}`: another time and/or text (each optional; a new `body` without
/// `mentions` has none).
pub fn update(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let id = id_arg(cmd)?;
    let (thread, mut at, mut message) = core.db.borrow().scheduled_get(id)?.ok_or_else(|| anyhow!("not_found"))?;
    if !cmd["at"].is_null() {
        at = time_arg(cmd)?;
    }
    if cmd["body"].is_string() {
        message["body"] = cmd["body"].clone();
        message["mentions"] = json!(cmd["mentions"].as_array().cloned().unwrap_or_default());
        let mut check = message.clone();
        check["thread"] = json!(thread);
        check_message(core, &check)?;
    }
    core.db.borrow().scheduled_set(id, at, &message)?;
    info!(thread = %thread, id, at, "scheduled message changed");
    announce(core, &thread);
    Ok(json!({"id": id}))
}

/// `schedule_delete {id}`.
pub fn delete(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let id = id_arg(cmd)?;
    let thread = core.db.borrow().scheduled_remove(id)?.ok_or_else(|| anyhow!("not_found"))?;
    info!(thread = %thread, id, "scheduled message deleted");
    announce(core, &thread);
    Ok(json!({"id": id}))
}

/// `schedule_send_now {id}`: sends a scheduled message right away.
pub fn send_now(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    core.require_registered()?;
    let id = id_arg(cmd)?;
    let (thread, _, mut message) = core.db.borrow().scheduled_get(id)?.ok_or_else(|| anyhow!("not_found"))?;
    message["thread"] = json!(thread);
    let sent = queue_message(core, &message, None, false, Release::Queue)?;
    // The message owns the files now.
    core.db.borrow().scheduled_detach(id)?;
    info!(thread = %thread, id, "scheduled message sent early");
    announce(core, &thread);
    Ok(sent)
}

/// Turns the scheduled messages that are due into outgoing messages, or into failed ones when they are too late or
/// the device cannot send. Called by the worker and on every `connect` (a scheduled wakeup connects; timers of the
/// core stand still while the system sleeps).
pub fn release_due(core: &Rc<Core>) {
    let refuse = crate::account::not_linked(core);
    if !core.registered() && !refuse {
        return; // no account, or the stored one could not be loaded (yet)
    }
    let now = now_ms();
    let due = match core.db.borrow().scheduled_take_due(now + EARLY_MS) {
        Ok(d) => d,
        Err(e) => {
            warn!(error = %e, "cannot read scheduled messages");
            return;
        }
    };
    let mut threads: Vec<String> = Vec::new();
    for (id, thread, at, mut message) in due {
        message["thread"] = json!(thread);
        let release = if refuse {
            Release::Refuse("not_linked")
        } else if now > at + LATE_LIMIT_MS {
            Release::Refuse("too_late")
        } else {
            Release::QueueUntil(at + LATE_LIMIT_MS)
        };
        match queue_message(core, &message, None, false, release) {
            Ok(sent) => info!(thread = %thread, id, message_id = %sent["message_id"], ?release, "scheduled message released"),
            Err(e) => {
                // Nothing can send it any more (group gone, file vanished): say so instead of dropping it silently.
                warn!(thread = %thread, id, error = %format!("{e:#}"), "scheduled message cannot be sent");
                let _ = std::fs::remove_dir_all(core.db.borrow().scheduled_dir(id));
                core.emit_error("send", format!("{e:#}"));
            }
        }
        if !threads.contains(&thread) {
            threads.push(thread);
        }
    }
    for t in &threads {
        announce(core, t);
    }
}

/// Releases scheduled messages at their time while the core runs.
pub async fn worker(core: Rc<Core>) {
    announce(&core, "");
    loop {
        release_due(&core);
        // Without an account (or before the stored one loaded) nothing is released; linking connects, which
        // releases.
        let active = core.registered() || crate::account::not_linked(&core);
        let next = core.db.borrow().scheduled_next().ok().flatten().filter(|_| active);
        let wait = next.map_or(MAX_SLEEP, |t| Duration::from_millis(u64::try_from(t - now_ms()).unwrap_or(0)).min(MAX_SLEEP));
        let _ = tokio::time::timeout(wait, core.scheduled_wake.notified()).await;
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
//! Test tool for the core without a user interface.
//!
//! Reads one JSON object per line from stdin: objects with "cmd" are queued as commands, objects with "q"
//! are answered as queries. Events and query answers are written to stdout, one JSON object per line.
//!
//!     sigmo-cli <data-dir> [--key <db-key>] [--demo <options-json>] [--linger <seconds>] [--video-log]
//!
//! `--demo` starts the core in demo mode (empty or demo data directory, no network; options as in
//! docs/schnittstelle.md, `{}` for the defaults). The key may also come from SIGMO_DB_KEY. After stdin ends the core keeps running for `--linger` seconds
//! (default 2, -1 = until interrupted) so that events of running commands still arrive. `--video-log` (build with
//! the feature `calls`) reports the video received in calls every two seconds:
//! `{"ev": "video_frames", "frames": [{"demux_id", "count", "width", "height"}]}`.

use std::io::{BufRead, Write};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use sigmo_core::{Config, EventSink};

struct Stdout;

impl EventSink for Stdout {
    fn deliver(&self, json: &str) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{json}");
        let _ = out.flush();
    }
}

fn main() -> Result<()> {
    sigmo_core::init_logging();
    let mut args = std::env::args().skip(1);
    let mut data_dir = None;
    let mut key = std::env::var("SIGMO_DB_KEY").unwrap_or_default();
    let mut linger: i64 = 2;
    let mut demo: Option<String> = None;
    let mut video_log = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--key" => key = args.next().context("--key needs a value")?,
            "--demo" => demo = Some(args.next().context("--demo needs options (JSON, {} for the defaults)")?),
            "--linger" => linger = args.next().context("--linger needs a value")?.parse()?,
            "--video-log" => video_log = true,
            "-h" | "--help" => {
                println!("usage: sigmo-cli <data-dir> [--key <db-key>] [--demo <options-json>] [--linger <seconds>] [--video-log]");
                return Ok(());
            }
            _ if data_dir.is_none() => data_dir = Some(a),
            other => bail!("unexpected argument: {other}"),
        }
    }
    let data_dir = data_dir.context("missing data directory")?;
    if video_log {
        log_video()?;
    }
    let core = match demo {
        Some(options) => sigmo_core::start_demo(data_dir, &options, Box::new(Stdout))?,
        None => sigmo_core::start(Config::new(data_dir, key), Box::new(Stdout))?,
    };

    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "quit" {
            break;
        }
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                Stdout.deliver(&json!({"ev": "cli_error", "message": e.to_string()}).to_string());
                continue;
            }
        };
        if v.get("q").is_some() {
            let answer = core.query(line);
            Stdout.deliver(&json!({"ev": "query", "q": v["q"], "answer": serde_json::from_str::<Value>(&answer).unwrap_or(Value::Null)}).to_string());
        } else {
            let id = core.command(line);
            Stdout.deliver(&json!({"ev": "queued", "id": id, "cmd": v["cmd"]}).to_string());
        }
    }
    if linger < 0 {
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
    std::thread::sleep(Duration::from_secs(linger as u64));
    core.shutdown();
    Ok(())
}

/// Counts the received video frames per device and reports them every two seconds.
#[cfg(feature = "calls")]
fn log_video() -> Result<()> {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    // demux id -> frames, last width and height
    let frames: Arc<Mutex<BTreeMap<u32, (u64, u32, u32)>>> = Arc::default();
    let sink = frames.clone();
    sigmo_calls_sys::set_remote_video_sink(Some(Box::new(move |demux_id, w, h, _| {
        if let Ok(mut f) = sink.lock() {
            let e = f.entry(demux_id).or_insert((0, w, h));
            *e = (e.0 + 1, w, h);
        }
    })))
    .map_err(|e| anyhow::anyhow!("calling library: {e}"))?;
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(2));
        let taken = std::mem::take(&mut *frames.lock().unwrap_or_else(|p| p.into_inner()));
        if !taken.is_empty() {
            let list: Vec<Value> = taken
                .into_iter()
                .map(|(d, (n, w, h))| json!({"demux_id": d, "count": n, "width": w, "height": h}))
                .collect();
            Stdout.deliver(&json!({"ev": "video_frames", "frames": list}).to_string());
        }
    });
    Ok(())
}

#[cfg(not(feature = "calls"))]
fn log_video() -> Result<()> {
    bail!("--video-log needs a build with the feature calls")
}

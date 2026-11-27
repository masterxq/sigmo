// SPDX-License-Identifier: AGPL-3.0-or-later
//! Logging: `tracing` with a filter that can be changed at run time.
//!
//! Output goes either to stderr (tests, command line tool) or to a `LogWriter` of the embedding application,
//! which merges it with its own log, anonymizes identifiers and stores it. Libraries that log protocol
//! content (presage, libsignal) are capped at `info` whatever the filter says: on `debug` they print sync
//! messages and keys.

use std::sync::{Mutex, OnceLock};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::filter::{EnvFilter, Targets};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::reload;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{Layer, Registry};

/// Filter when neither `SIGMO_LOG` nor the application gives one.
pub const DEFAULT_FILTER: &str = "warn,sqlx=error,sigmo_core=info";

/// Libraries that never log below `info`.
const CAPPED: [&str; 6] =
    ["presage", "presage_store_sqlite", "libsignal_service", "libsignal_protocol", "libsignal_net", "libsignal_core"];

/// Receives formatted log lines (level 1 = error .. 5 = trace). Called from any thread.
pub trait LogWriter: Send + Sync + 'static {
    fn write(&self, level: u8, target: &str, message: &str);
}

static RELOAD: OnceLock<reload::Handle<EnvFilter, Registry>> = OnceLock::new();
/// The filter comes from `SIGMO_LOG`; the application may not change it.
static FROM_ENV: OnceLock<bool> = OnceLock::new();
/// Serializes initialization (stderr and writer variants).
static INIT: Mutex<()> = Mutex::new(());

fn cap() -> Targets {
    CAPPED.iter().fold(Targets::new().with_default(Level::TRACE), |t, c| t.with_target(*c, Level::INFO))
}

fn parse(filter: &str) -> Option<EnvFilter> {
    EnvFilter::try_new(filter).ok()
}

/// The filter to start with and whether it comes from the environment.
fn initial(filter: &str) -> (EnvFilter, bool) {
    if let Some(f) = std::env::var("SIGMO_LOG").ok().as_deref().and_then(parse) {
        return (f, true);
    }
    (parse(filter).unwrap_or_else(|| EnvFilter::new(DEFAULT_FILTER)), false)
}

fn install(filter: &str, writer: Box<dyn LogWriter>) {
    let _lock = INIT.lock().unwrap_or_else(|p| p.into_inner());
    if RELOAD.get().is_some() {
        return;
    }
    let (filter, from_env) = initial(filter);
    let (filter, handle) = reload::Layer::new(filter);
    // The capped output sits under the reloadable filter; the registry is the base of both.
    let subscriber = Registry::default().with(filter).with(WriterLayer(writer).with_filter(cap()));
    if subscriber.try_init().is_ok() {
        let _ = RELOAD.set(handle);
        let _ = FROM_ENV.set(from_env);
    }
}

/// Logs to stderr. Safe to call repeatedly; the first initialization wins.
pub fn init_logging() {
    install(DEFAULT_FILTER, Box::new(Stderr));
}

/// Logs to `writer` with `filter` (an `EnvFilter` directive such as "warn,sigmo_core=debug"; invalid or
/// empty = default). Must come before any other initialization to take effect.
pub fn init_logging_with(writer: Box<dyn LogWriter>, filter: &str) {
    install(filter, writer);
}

/// Changes the filter. False when it is invalid, when logging is not initialized, or when `SIGMO_LOG` set it.
pub fn set_filter(filter: &str) -> bool {
    if FROM_ENV.get().copied().unwrap_or(true) {
        return false;
    }
    let (Some(handle), Some(f)) = (RELOAD.get(), parse(filter)) else { return false };
    handle.reload(f).is_ok()
}

fn level_number(level: &Level) -> u8 {
    match *level {
        Level::ERROR => 1,
        Level::WARN => 2,
        Level::INFO => 3,
        Level::DEBUG => 4,
        Level::TRACE => 5,
    }
}

/// "LEVEL target: message" on stderr.
struct Stderr;

impl LogWriter for Stderr {
    fn write(&self, level: u8, target: &str, message: &str) {
        let name = ["", "ERROR", "WARN", "INFO", "DEBUG", "TRACE"].get(usize::from(level)).copied().unwrap_or("");
        eprintln!("{name:>5} {target}: {message}");
    }
}

struct WriterLayer(Box<dyn LogWriter>);

impl<S: Subscriber> Layer<S> for WriterLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut line = Line::default();
        event.record(&mut line);
        let meta = event.metadata();
        self.0.write(level_number(meta.level()), meta.target(), &line.finish());
    }
}

/// "message key=value key=value".
#[derive(Default)]
struct Line {
    message: String,
    fields: String,
}

impl Line {
    fn finish(self) -> String {
        if self.fields.is_empty() {
            self.message
        } else if self.message.is_empty() {
            self.fields.trim_start().to_owned()
        } else {
            format!("{}{}", self.message, self.fields)
        }
    }
}

impl Visit for Line {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_owned();
        } else {
            self.fields.push_str(&format!(" {}={}", field.name(), value));
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        } else {
            self.fields.push_str(&format!(" {}={:?}", field.name(), value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capped_libraries() {
        let t = cap();
        assert!(t.would_enable("presage::manager", &Level::INFO));
        assert!(!t.would_enable("presage::manager", &Level::DEBUG));
        assert!(!t.would_enable("libsignal_service::websocket", &Level::TRACE));
        assert!(t.would_enable("sigmo_core::receive", &Level::TRACE));
    }

    #[test]
    fn line_format() {
        let mut l = Line::default();
        l.message = "queue empty".into();
        l.fields = " count=3 ms=40".into();
        assert_eq!(l.finish(), "queue empty count=3 ms=40");
        assert_eq!(Line { message: String::new(), fields: " a=1".into() }.finish(), "a=1");
    }

    #[test]
    fn invalid_filters_are_rejected() {
        assert!(parse("warn,sigmo_core=debug").is_some());
        assert!(parse("sigmo_core=loud").is_none());
    }
}

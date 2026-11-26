// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sigmo messaging core: account state, receive loop, outgoing queue and timeline database.
//! Knows nothing about Qt; the C++ side talks to it through JSON commands, queries and events
//! (see docs/schnittstelle.md).

pub mod account;
pub mod attachments;
pub mod audio;
pub mod core;
pub mod groups;
pub mod identity;
pub mod ids;
pub mod media;
pub mod options;
pub mod presage_ext;
pub mod profile;
pub mod receive;
pub mod send;
pub mod service;
pub mod timeline;

#[cfg(test)]
mod tests;

pub use crate::core::{start, Config, CoreHandle, EventSink};
pub use presage;
pub use presage_store_sqlite;

/// Logs to stderr, filtered by `SIGMO_LOG` (default: warnings, info for sigmo). Safe to call repeatedly.
pub fn init_logging() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_env("SIGMO_LOG").unwrap_or_else(|_| EnvFilter::new("warn,sqlx=error,sigmo_core=info"));
    let ansi = std::io::IsTerminal::is_terminal(&std::io::stderr());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(ansi)
        .with_writer(std::io::stderr)
        .try_init();
}

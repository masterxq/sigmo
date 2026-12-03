// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sigmo messaging core: account state, receive loop, outgoing queue and timeline database.
//! Knows nothing about Qt; the C++ side talks to it through JSON commands, queries and events
//! (see docs/schnittstelle.md).

pub mod account;
pub mod attachments;
pub mod audio;
pub mod calls;
pub mod chat_state;
pub mod core;
pub mod deletes;
pub mod demo;
pub mod group_link;
pub mod groups;
pub mod identity;
pub mod ids;
pub mod logging;
pub mod media;
pub mod net;
pub mod options;
pub mod presage_ext;
pub mod profile;
pub mod receive;
pub mod scheduled;
pub mod send;
pub mod service;
pub mod stickers;
pub mod storage;
pub mod sync;
pub mod timeline;

#[cfg(test)]
mod tests;

pub use crate::core::{start, start_demo, Config, CoreHandle, EventSink};
pub use presage;
pub use presage_store_sqlite;

pub use crate::logging::{init_logging, init_logging_with, set_filter as set_log_filter, LogWriter};

// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sigmo messaging core: account state, receive loop, outgoing queue and timeline database.
//! Knows nothing about Qt; the C++ side talks to it through JSON commands, queries and events.

pub mod identity;
pub mod timeline;

pub use presage;
pub use presage_store_sqlite;

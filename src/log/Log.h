// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QByteArray>
#include <QString>

#include <functional>

// One log stream for the whole program: Qt categories (LogCategories.h) and the Rust core (category "rust", fed by
// RustCore) go through one message handler with one format:
//
//   2026-11-27T10:15:02.123 I sigmo.sync: fetch starts
//
// Every line is anonymised before it leaves the process: ACIs and other UUIDs, group ids (64 hex digits), other
// 16-byte ids in hex and phone numbers become stable pseudonyms (<aci:1a2b3c>, <grp:...>, <id:...>, <tel:...>, keyed
// with a per-installation salt so they cannot be looked up), absolute paths become <path>. Message texts, names and
// contents are never logged by the code.
//
// Lines go to stderr (the journal) and optionally into a size-limited file.
namespace Log
{
enum class Level {
    Quiet, // warnings and errors
    Normal, // plus the course of events (info)
    Debug, // plus details of Sigmo and the core
    Trace, // plus every core event and query, and the libraries below the core
};

Level levelFromString(const QString &name);
QString levelName(Level level);

// Installs the message handler. Safe to call once at start-up; before that Qt's default handler is used.
void install();

// Applies the level to the Qt categories and to the Rust core (through the hook). QT_LOGGING_RULES in the
// environment still wins for Qt, SIGMO_LOG for Rust.
void setLevel(Level level);
Level level();
// Filter string for the Rust core (tracing EnvFilter syntax) for a level.
QString rustFilter(Level level);
// Called with the Rust filter whenever the level changes (RustCore forwards it to the core).
void setRustFilterHook(std::function<void(const QString &filter)> hook);

// Key for the pseudonyms; random per installation, kept by the caller.
void setSalt(const QByteArray &salt);

// Log file (anonymised like the journal output). At most two files of MaxFileBytes each are kept.
constexpr qint64 MaxFileBytes = 512 * 1024;
void setFileEnabled(bool enabled);
bool fileEnabled();
QString filePath();
// Copies the current log (older part first) to path. Returns false if there is no log or it cannot be written.
bool exportTo(const QString &path);

// Replaces identifiers, phone numbers and paths in text by pseudonyms.
QString anonymize(const QString &text);

// Writes one line from outside Qt's logging (the Rust core): level 1 error .. 5 trace, target is the Rust module.
void writeRust(int level, const QString &target, const QString &message);
}

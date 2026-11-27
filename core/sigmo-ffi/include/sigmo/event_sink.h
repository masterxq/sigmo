// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <cstdint>

#include "rust/cxx.h"

namespace sigmo::ffi {

// Receives events of the Rust core as JSON. deliver() is called from the core thread: implementations
// copy the string and post it to the Qt main thread (Qt::QueuedConnection), nothing else.
class EventSink
{
public:
    virtual ~EventSink() = default;
    virtual void deliver(rust::Str json) const = 0;
};

// Receives the log of the Rust core: level 1 = error, 2 = warn, 3 = info, 4 = debug, 5 = trace; target is the
// Rust module path; message is the text with fields as " key=value", without time stamp. write() is called from
// any thread and must be thread safe.
class LogSink
{
public:
    virtual ~LogSink() = default;
    virtual void write(std::uint8_t level, rust::Str target, rust::Str message) const = 0;
};

} // namespace sigmo::ffi

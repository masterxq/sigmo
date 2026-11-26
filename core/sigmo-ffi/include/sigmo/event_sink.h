// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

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

} // namespace sigmo::ffi

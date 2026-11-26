# SPDX-License-Identifier: AGPL-3.0-or-later
# Connection policy (SyncScheduler). Depends on Qt Core only so it can be tested with fakes.
add_library(sigmo_sync STATIC
    Backoff.cpp Backoff.h
    SyncClock.cpp SyncClock.h
    SyncPorts.h
    SyncScheduler.cpp SyncScheduler.h
)
# CoreBackend's meta object comes from sigmo_bridge (or a test stand-in).
target_link_libraries(sigmo_sync PUBLIC sigmo_common Qt6::Core)

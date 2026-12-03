// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QLoggingCategory>

// All logging categories of the C++ side, in one place. Their output is filtered by Log::setLevel(); the names all
// start with "sigmo." so that one rule switches them. Rust log lines arrive in category "rust" (see Log.h).
Q_DECLARE_LOGGING_CATEGORY(lcMain) // sigmo.main: process start, links, signals
Q_DECLARE_LOGGING_CATEGORY(lcApp) // sigmo.app: window and QML engine life cycle
Q_DECLARE_LOGGING_CATEGORY(lcBoot) // sigmo.boot: database key and core start
Q_DECLARE_LOGGING_CATEGORY(lcKey) // sigmo.key: Secret Service
Q_DECLARE_LOGGING_CATEGORY(lcCore) // sigmo.core: commands with duration and result
Q_DECLARE_LOGGING_CATEGORY(lcTrace) // sigmo.trace: every core event and query (level "trace" only)
Q_DECLARE_LOGGING_CATEGORY(lcSync) // sigmo.sync: scheduler decisions
Q_DECLARE_LOGGING_CATEGORY(lcWakeup) // sigmo.wakeup: scheduled wakeups (PowerDevil)
Q_DECLARE_LOGGING_CATEGORY(lcSleep) // sigmo.sleep: logind
Q_DECLARE_LOGGING_CATEGORY(lcClockJump) // sigmo.clockjump
Q_DECLARE_LOGGING_CATEGORY(lcNetwork) // sigmo.network
Q_DECLARE_LOGGING_CATEGORY(lcPower) // sigmo.power: UPower
Q_DECLARE_LOGGING_CATEGORY(lcSettings) // sigmo.settings
Q_DECLARE_LOGGING_CATEGORY(lcNotify) // sigmo.notify: notifications
Q_DECLARE_LOGGING_CATEGORY(lcTray) // sigmo.tray
Q_DECLARE_LOGGING_CATEGORY(lcContacts) // sigmo.contacts: contact directory and phone book
Q_DECLARE_LOGGING_CATEGORY(lcUi) // sigmo.ui: SigmoApi and models
Q_DECLARE_LOGGING_CATEGORY(lcVoice) // sigmo.voice: recording voice messages
Q_DECLARE_LOGGING_CATEGORY(lcCall) // sigmo.call: calls (state, ringing, inhibitors, camera)
Q_DECLARE_LOGGING_CATEGORY(lcPerf) // sigmo.perf: time until navigation steps are on screen (debug)

// SPDX-License-Identifier: AGPL-3.0-or-later
#include "LogCategories.h"

// Defaults are "info and up"; Log::setLevel() replaces them through filter rules.
Q_LOGGING_CATEGORY(lcMain, "sigmo.main", QtInfoMsg)
Q_LOGGING_CATEGORY(lcApp, "sigmo.app", QtInfoMsg)
Q_LOGGING_CATEGORY(lcBoot, "sigmo.boot", QtInfoMsg)
Q_LOGGING_CATEGORY(lcKey, "sigmo.key", QtInfoMsg)
Q_LOGGING_CATEGORY(lcCore, "sigmo.core", QtInfoMsg)
Q_LOGGING_CATEGORY(lcTrace, "sigmo.trace", QtWarningMsg)
Q_LOGGING_CATEGORY(lcSync, "sigmo.sync", QtInfoMsg)
Q_LOGGING_CATEGORY(lcWakeup, "sigmo.wakeup", QtInfoMsg)
Q_LOGGING_CATEGORY(lcSleep, "sigmo.sleep", QtInfoMsg)
Q_LOGGING_CATEGORY(lcClockJump, "sigmo.clockjump", QtInfoMsg)
Q_LOGGING_CATEGORY(lcNetwork, "sigmo.network", QtInfoMsg)
Q_LOGGING_CATEGORY(lcPower, "sigmo.power", QtInfoMsg)
Q_LOGGING_CATEGORY(lcSettings, "sigmo.settings", QtInfoMsg)
Q_LOGGING_CATEGORY(lcNotify, "sigmo.notify", QtInfoMsg)
Q_LOGGING_CATEGORY(lcTray, "sigmo.tray", QtInfoMsg)
Q_LOGGING_CATEGORY(lcContacts, "sigmo.contacts", QtInfoMsg)
Q_LOGGING_CATEGORY(lcUi, "sigmo.ui", QtInfoMsg)
Q_LOGGING_CATEGORY(lcVoice, "sigmo.voice", QtInfoMsg)
Q_LOGGING_CATEGORY(lcCall, "sigmo.call", QtInfoMsg)
Q_LOGGING_CATEGORY(lcPerf, "sigmo.perf", QtInfoMsg)

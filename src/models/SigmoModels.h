// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

class CoreBackend;
class QObject;
class SigmoApi;

namespace SigmoModels
{
// Registers the QML types of module "org.sigmo.models" 1.0 (singleton Sigmo, ThreadListModel, MessageModel,
// ContactModel, GroupMemberModel) and binds them to the given core. Call once, before the QML engine loads
// anything. settings is an optional QObject with the platform settings (see SigmoApi::settings); it may also
// be set later via SigmoApi::setSettings(). Ownership of core and settings stays with the caller.
SigmoApi *initialize(CoreBackend *core, QObject *settings = nullptr);

// The singleton created by initialize(), or nullptr.
SigmoApi *api();
}

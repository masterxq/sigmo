// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

class ContactDirectory;
class CoreBackend;
class QObject;
class QQmlEngine;
class SigmoApi;

namespace SigmoModels
{
// Registers the QML types of module "org.sigmo.models" 1.0 (singleton Sigmo, ThreadListModel, MessageModel,
// ContactModel, GroupMemberModel, PhoneBookModel, NavigationTiming, VoiceRecorder, CallLogModel; CallSession as the
// type of Sigmo.call) and binds them to the given core and contact
// directory (which also carries the phone book). Call once, before the QML engine loads anything; the settings object
// for QML is set with SigmoApi::setSettings(). Ownership of the arguments stays with the caller. Also installs
// TouchInput, which the QML relies on for touch (no hover left behind by a tap, no focus taken by a tap).
SigmoApi *initialize(CoreBackend *core, ContactDirectory *contacts);

// The singleton created by initialize(), or nullptr.
SigmoApi *api();

// Adds the image providers the models use ("sigmo-phonebook") to the engine, if not there yet. The models
// call this themselves through ensureImageProviders(); an app may call it right after creating an engine.
void registerImageProviders(QQmlEngine *engine);
// Same for the engine that created the given QML object (no-op outside QML).
void ensureImageProviders(QObject *qmlObject);
}

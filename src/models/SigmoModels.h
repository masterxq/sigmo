// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

class CoreBackend;
class QObject;
class QQmlEngine;
class SigmoApi;

namespace SigmoModels
{
// Registers the QML types of module "org.sigmo.models" 1.0 (singleton Sigmo, ThreadListModel, MessageModel,
// ContactModel, GroupMemberModel, PhoneBookModel) and binds them to the given core. Call once, before the QML
// engine loads anything. settings is an optional QObject with the platform settings (see SigmoApi::settings); it
// may also be set later via SigmoApi::setSettings(). Ownership of core and settings stays with the caller.
SigmoApi *initialize(CoreBackend *core, QObject *settings = nullptr);

// The singleton created by initialize(), or nullptr.
SigmoApi *api();

// Attaches the phone book (the platform's AddressBook, or any QObject with the same invokables nameFor(QString),
// hasPhoto(QString), photoImage(QString), entryList(), a bool property "enabled" and a changed() signal).
// Names from it take precedence over Signal profile names, its photos are the fallback for contacts without a
// profile picture, and "New chat" lists its entries. nullptr detaches. Ownership stays with the caller.
void setAddressBook(QObject *addressBook);

// Adds the image providers the models use ("sigmo-phonebook") to the engine, if not there yet. The models
// call this themselves through ensureImageProviders(); an app may call it right after creating an engine.
void registerImageProviders(QQmlEngine *engine);
// Same for the engine that created the given QML object (no-op outside QML).
void ensureImageProviders(QObject *qmlObject);
}

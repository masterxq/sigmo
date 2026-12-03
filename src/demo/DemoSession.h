// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QJsonObject>
#include <QObject>
#include <QTemporaryDir>

class AddressBook;
class ContactDirectory;
class CoreBackend;
class QAbstractItemModel;
class RustCore;
class Settings;
class SigmoApi;
class UiSettings;

// Sigmo without a Signal account, kept apart from the user's data: the core in demo mode (sample account and data,
// no network, the same protocol behaviour as with an account), the settings in a file of their own (the autostart
// entry included), a sample phone book. Everything lives in a temporary directory that goes away with the session.
//
// sigmo --demo runs the whole program on core(), settings() and phoneBook(). The UI preview and the UI tests use
// setUpModels() instead, which binds the QML models without the platform services (no tray, notifications, D-Bus).
class DemoSession : public QObject
{
    Q_OBJECT
public:
    struct Options {
        // Start with an account and sample chats; otherwise unregistered (onboarding).
        bool registered = true;
        // Linking completes after this time (ms).
        int linkDelayMs = 8000;
        // Incoming messages and typing every few seconds.
        bool simulate = false;
    };

    explicit DemoSession(const Options &options, QObject *parent = nullptr);
    ~DemoSession() override;

    CoreBackend *core() const;
    Settings *settings() const { return m_settings; }
    // Sample phone book in the shape of KPeople's PersonsModel, for AddressBook::setSourceModel().
    QAbstractItemModel *phoneBook() const { return m_phoneBook; }
    // A file in the session directory.
    QString filePath(const QString &name) const;

    // Binds the QML models (SigmoModels) to this session: contact directory with the sample phone book (switched by
    // the setting), UiSettings, the UI state file. Without the scheduler the session keeps the core connected
    // whenever there is an account, as with a visible window. Once per process; returns the API.
    SigmoApi *setUpModels();
    // Set by setUpModels().
    AddressBook *addressBook() const { return m_addressBook; }

    // First thread whose title starts with the given text (case-insensitive), else an empty string.
    QString threadByTitle(const QString &title) const;

    // Scripted events: someone types in the thread, a call comes in (a real call with the demo counterpart), sending
    // is held behind a captcha challenge, the phone unlinks this device (account state "unlinked" once the core
    // noticed).
    void typing(const QString &thread);
    void incomingCall(const QString &thread, bool video);
    // The demo person ends the call (also one still ringing).
    void endCall();
    // A member of the group starts a call in it (with ring, it rings here) or joins the running one; all demo
    // people leave it.
    void groupCall(const QString &thread, bool ring);
    void endGroupCall(const QString &thread);
    void sendCaptcha();
    void unlink();

private:
    void demoCommand(const QString &action, const QString &thread = {}, QJsonObject fields = {});

    QTemporaryDir m_dir;
    RustCore *m_core;
    Settings *m_settings;
    QAbstractItemModel *m_phoneBook;
    AddressBook *m_addressBook = nullptr;
    ContactDirectory *m_contacts = nullptr;
    UiSettings *m_uiSettings = nullptr;
};

// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QJsonObject>
#include <QObject>

class AddressBook;
class Application;
class CallInhibitor;
class ClockJumpDetector;
class ContactDirectory;
class CoreBackend;
class NetworkMonitor;
class Notifier;
class PowerState;
class Settings;
class SigmoApi;
class SleepMonitor;
class SyncScheduler;
class TrayIndicator;
class WakeupScheduler;

// Creates the platform services and wires them to the core, the settings, the window life cycle and the QML API.
class Services : public QObject
{
    Q_OBJECT
public:
    // settings is not owned.
    Services(CoreBackend *core, Application *app, Settings *settings, QObject *parent = nullptr);

    Settings *settings() const { return m_settings; }
    SyncScheduler *scheduler() const { return m_scheduler; }
    Notifier *notifier() const { return m_notifier; }
    AddressBook *addressBook() const { return m_addressBook; }
    ContactDirectory *contacts() const { return m_contacts; }

    // Connects the QML API: active chat and window state, sync status, fetch requests, replies from notifications,
    // the call (answers from its notification, inhibitors).
    void attachApi(SigmoApi *api);

    // Starts scheduling; call once the first start attempt of the core is over.
    void start();

    // Sigmo cannot receive messages (start-up failed): the tray shows the problem, and when no window is visible a
    // notification asks to open Sigmo. Cleared once the core runs.
    void reportProblem(const QString &text);
    void clearProblem();

private:
    void applySettings();
    void sendNetworkState();
    void publishSyncStatus();
    void onCoreEvent(const QString &type, const QJsonObject &payload);

    CoreBackend *m_core;
    Application *m_app;
    Settings *m_settings;
    SigmoApi *m_api = nullptr;
    NetworkMonitor *m_network;
    SleepMonitor *m_sleep;
    WakeupScheduler *m_wakeup;
    ClockJumpDetector *m_jump;
    PowerState *m_power;
    SyncScheduler *m_scheduler;
    AddressBook *m_addressBook;
    ContactDirectory *m_contacts;
    Notifier *m_notifier;
    TrayIndicator *m_tray;
    CallInhibitor *m_callInhibitor;
    // The problem notification stands for a send challenge (cleared when it is solved).
    bool m_captchaProblem = false;
    // The tray and a notification say that the service no longer accepts this device.
    bool m_unlinkedProblem = false;
};

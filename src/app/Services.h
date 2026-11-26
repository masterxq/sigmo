// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>

class AddressBook;
class Application;
class ClockJumpDetector;
class CoreBackend;
class NetworkMonitor;
class Notifier;
class PowerState;
class Settings;
class SleepMonitor;
class SyncScheduler;
class TrayIndicator;
class WakeupScheduler;

// Creates the platform services and wires them to the core and to the window life cycle.
class Services : public QObject
{
    Q_OBJECT
public:
    Services(CoreBackend *core, Application *app, QObject *parent = nullptr);

    Settings *settings() const { return m_settings; }
    SyncScheduler *scheduler() const { return m_scheduler; }
    Notifier *notifier() const { return m_notifier; }
    AddressBook *addressBook() const { return m_addressBook; }
    NetworkMonitor *network() const { return m_network; }

    // Starts scheduling; call once the core runs.
    void start();

    // Sigmo cannot receive messages (start-up failed): the tray shows the problem, and when no window is visible a
    // notification asks to open Sigmo. Cleared once the core runs.
    void reportProblem(const QString &text);
    void clearProblem();

public Q_SLOTS:
    // The UI reports which thread is on screen ({} for none), so its messages do not raise notifications.
    void setActiveThread(const QString &thread);

Q_SIGNALS:
    // Open the window on a thread and focus the message input (reply from a notification).
    void replyRequested(const QString &thread);

private:
    void applySettings();
    void onCoreEvent(const QString &type, const QJsonObject &payload);

    CoreBackend *m_core;
    Application *m_app;
    Settings *m_settings;
    NetworkMonitor *m_network;
    SleepMonitor *m_sleep;
    WakeupScheduler *m_wakeup;
    ClockJumpDetector *m_jump;
    PowerState *m_power;
    SyncScheduler *m_scheduler;
    Notifier *m_notifier;
    TrayIndicator *m_tray;
    AddressBook *m_addressBook;
    QString m_ownNumber;
};

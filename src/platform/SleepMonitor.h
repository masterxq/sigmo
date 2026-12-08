// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "sync/SyncPorts.h"

#include <QDBusConnection>
#include <QDBusUnixFileDescriptor>
#include <QObject>
#include <QTimer>

class QDBusServiceWatcher;

// Sleep signals from systemd-logind:
// - holds a "delay" inhibitor while awake, so aboutToSleep() handlers get time before the system suspends;
//   releaseSleepDelay() (or a 2 s failsafe) lets the suspend continue
// - emits resumed() after PrepareForSleep(false) and takes a new delay inhibitor
// - reports signals that arrive together (queued while the process was frozen) by their outcome: aboutToSleep()
//   when the system is about to sleep, resumed() when it is awake and slept meanwhile
// - blockSleep() hands out RAII "block" inhibitors for fetches
// Without logind (isAvailable() false) all of this is a no-op and blockSleep() returns an empty blocker.
class SleepMonitor : public QObject, public SleepControl
{
    Q_OBJECT
    Q_PROPERTY(bool available READ isAvailable NOTIFY availableChanged)

public:
    // bus defaults to the system bus; tests can pass a private bus.
    explicit SleepMonitor(QObject *parent = nullptr);
    SleepMonitor(const QDBusConnection &bus, QObject *parent = nullptr);
    ~SleepMonitor() override;

    bool isAvailable() const;
    bool holdsDelayInhibitor() const;
    // Longest time a suspend is delayed even if releaseSleepDelay() is never called. Default 2 s.
    void setMaxDelayMs(int ms);

    std::unique_ptr<SleepBlocker> blockSleep(const QString &why) override;
    void releaseSleepDelay() override;

Q_SIGNALS:
    void aboutToSleep();
    void resumed();
    void availableChanged(bool available);

private Q_SLOTS:
    void onPrepareForSleep(bool start);
    void reportSettled();

private:
    void connectToLogind();
    void disconnectFromLogind();
    void takeDelayInhibitor();
    void setAvailable(bool available);

    QDBusConnection m_bus;
    QDBusServiceWatcher *m_watcher;
    QDBusUnixFileDescriptor m_delayFd;
    QTimer m_failsafe;
    QTimer m_settle;
    bool m_available = false;
    bool m_connected = false;
    bool m_sleeping = false;
    // What the last report said, and whether the system woke since.
    bool m_reportedSleeping = false;
    bool m_wokeMeanwhile = false;
    quint64 m_delayRequest = 0;
};

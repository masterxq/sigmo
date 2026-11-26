// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "sync/SyncPorts.h"

#include <QDBusConnection>
#include <QDateTime>

class QDBusServiceWatcher;

// Scheduled wakeup from suspend through PowerDevil (org.kde.Solid.PowerManagement.scheduleWakeup). PowerDevil arms a
// CLOCK_REALTIME_ALARM timerfd and calls org.kde.PowerManagement.wakeupCallback(cookie) on the object exported here.
// Only one wakeup is kept: scheduling again replaces the previous one.
//
// isWakeupAvailable() is false while PowerDevil is missing or lacks the API. Note that PowerDevil falls back to
// CLOCK_REALTIME without CAP_WAKE_ALARM: the callback then still arrives while awake, but the device is not woken.
class WakeupScheduler : public WakeupControl
{
    Q_OBJECT
    Q_CLASSINFO("D-Bus Interface", "org.kde.PowerManagement")

public:
    static constexpr auto ObjectPath = "/org/sigmo/Sigmo/Wakeup";

    explicit WakeupScheduler(QObject *parent = nullptr);
    WakeupScheduler(const QDBusConnection &bus, QObject *parent = nullptr);
    ~WakeupScheduler() override;

    bool isWakeupAvailable() const override;
    void scheduleWakeup(const QDateTime &at) override;
    void clearWakeup() override;

    // Time of the wakeup currently requested (invalid if none).
    QDateTime scheduledAt() const;
    // Cookie PowerDevil returned for the pending wakeup, 0 if none.
    uint cookie() const;

public Q_SLOTS:
    // Called by PowerDevil over D-Bus.
    Q_SCRIPTABLE void wakeupCallback(int cookie);

Q_SIGNALS:
    // A scheduleWakeup call was rejected (e.g. time in the past).
    void scheduleFailed(const QString &error);

private:
    void probe();
    void setAvailable(bool available);
    void sendSchedule();
    void sendClear(uint cookie);

    QDBusConnection m_bus;
    QDBusServiceWatcher *m_watcher;
    QDateTime m_target;
    uint m_cookie = 0;
    quint64 m_request = 0;
    bool m_available = false;
    bool m_registered = false;
};

// SPDX-License-Identifier: AGPL-3.0-or-later
#include "SyncClock.h"

#include <QElapsedTimer>
#include <QTimer>

#include <algorithm>
#include <limits>

namespace
{
class QtSyncTimer : public SyncTimer
{
public:
    explicit QtSyncTimer(QObject *parent)
        : SyncTimer(parent)
    {
        m_timer.setSingleShot(true);
        // Coarse timers let the kernel batch wakeups; precision of a few percent is plenty here.
        m_timer.setTimerType(Qt::CoarseTimer);
        connect(&m_timer, &QTimer::timeout, this, &SyncTimer::timeout);
    }

    void start(qint64 ms) override
    {
        m_timer.start(std::chrono::milliseconds(std::clamp<qint64>(ms, 0, std::numeric_limits<int>::max())));
    }
    void stop() override
    {
        m_timer.stop();
    }
    bool isActive() const override
    {
        return m_timer.isActive();
    }

private:
    QTimer m_timer;
};

class QtSyncClock : public SyncClock
{
public:
    QtSyncClock()
    {
        m_elapsed.start();
    }
    qint64 monotonicMs() const override
    {
        return m_elapsed.elapsed();
    }
    QDateTime now() const override
    {
        return QDateTime::currentDateTime();
    }
    SyncTimer *createTimer(QObject *parent) override
    {
        return new QtSyncTimer(parent);
    }

private:
    QElapsedTimer m_elapsed;
};
}

SyncClock *SyncClock::system()
{
    static QtSyncClock clock;
    return &clock;
}

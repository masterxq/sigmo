// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "bridge/CoreBackend.h"
#include "sync/SyncClock.h"
#include "sync/SyncPorts.h"

#include <QHash>
#include <QJsonObject>
#include <QList>
#include <QPointer>
#include <QStringList>

#include <algorithm>
#include <limits>

class VirtualClock;

// Timer driven by VirtualClock::advance().
class VirtualTimer : public SyncTimer
{
    Q_OBJECT
public:
    VirtualTimer(VirtualClock *clock, QObject *parent);
    void start(qint64 ms) override;
    void stop() override
    {
        m_due = -1;
    }
    bool isActive() const override
    {
        return m_due >= 0;
    }
    qint64 due() const
    {
        return m_due;
    }
    void fire()
    {
        m_due = -1;
        Q_EMIT timeout();
    }

private:
    VirtualClock *m_clock;
    qint64 m_due = -1;
};

// Monotonic and wall time under test control. sleepFor() moves only the wall clock, like a suspend.
class VirtualClock : public SyncClock
{
public:
    explicit VirtualClock(QDateTime start = QDateTime(QDate(2026, 11, 26), QTime(12, 0)))
        : m_start(start)
    {
    }
    qint64 monotonicMs() const override
    {
        return m_mono;
    }
    QDateTime now() const override
    {
        return m_start.addMSecs(m_mono + m_slept);
    }
    SyncTimer *createTimer(QObject *parent) override
    {
        auto *t = new VirtualTimer(this, parent);
        m_timers.append(t);
        return t;
    }

    // Advances monotonic time, firing due timers in order.
    void advance(qint64 ms)
    {
        const qint64 target = m_mono + ms;
        for (;;) {
            VirtualTimer *next = nullptr;
            for (const auto &t : std::as_const(m_timers)) {
                if (t && t->isActive() && t->due() <= target && (!next || t->due() < next->due())) {
                    next = t;
                }
            }
            if (!next) {
                break;
            }
            m_mono = std::max(m_mono, next->due());
            next->fire();
        }
        m_mono = target;
    }
    void sleepFor(qint64 ms)
    {
        m_slept += ms;
    }
    void setWallStart(const QDateTime &start)
    {
        m_start = start;
    }

private:
    QDateTime m_start;
    qint64 m_mono = 0;
    qint64 m_slept = 0;
    QList<QPointer<VirtualTimer>> m_timers;
};

inline VirtualTimer::VirtualTimer(VirtualClock *clock, QObject *parent)
    : SyncTimer(parent)
    , m_clock(clock)
{
}

inline void VirtualTimer::start(qint64 ms)
{
    m_due = m_clock->monotonicMs() + std::max<qint64>(0, ms);
}

// Records commands as "connect:persistent", "connect:drain", "disconnect", "send", ... into a shared log.
class FakeCore : public CoreBackend
{
    Q_OBJECT
public:
    explicit FakeCore(QStringList *log)
        : m_log(log)
    {
    }
    void emitEvent(const QString &type, QJsonObject payload = {})
    {
        payload.insert(QLatin1String("ev"), type);
        deliver(payload);
    }
    void connection(const QString &state, const QString &error = {})
    {
        QJsonObject p{{QLatin1String("state"), state}};
        if (!error.isEmpty()) {
            p.insert(QLatin1String("error"), error);
        }
        emitEvent(QStringLiteral("connection"), p);
    }

    QList<QJsonObject> commands;
    QList<QJsonObject> queries;
    QJsonValue queryReply;
    // Answers of particular queries ("q"), before queryReply.
    QHash<QString, QJsonValue> queryReplies;

protected:
    qint64 sendCommand(const QJsonObject &cmd) override
    {
        commands.append(cmd);
        QString entry = cmd.value(QLatin1String("cmd")).toString();
        if (cmd.contains(QLatin1String("mode"))) {
            entry += QLatin1Char(':') + cmd.value(QLatin1String("mode")).toString();
        }
        m_log->append(entry);
        return commands.size();
    }
    QJsonValue runQuery(const QJsonObject &q) override
    {
        queries.append(q);
        return queryReplies.value(q.value(QLatin1String("q")).toString(), queryReply);
    }
    bool stopCore() override
    {
        return true;
    }

private:
    QStringList *m_log;
};

class FakeBlocker : public SleepBlocker
{
public:
    FakeBlocker(int *active, QStringList *log)
        : m_active(active)
        , m_log(log)
    {
        ++*m_active;
        m_log->append(QStringLiteral("block"));
    }
    ~FakeBlocker() override
    {
        --*m_active;
        m_log->append(QStringLiteral("unblock"));
    }

private:
    int *m_active;
    QStringList *m_log;
};

class FakeSleep : public SleepControl
{
public:
    explicit FakeSleep(QStringList *log)
        : m_log(log)
    {
    }
    std::unique_ptr<SleepBlocker> blockSleep(const QString &) override
    {
        return std::make_unique<FakeBlocker>(&activeBlockers, m_log);
    }
    void releaseSleepDelay() override
    {
        ++delayReleases;
        m_log->append(QStringLiteral("release-delay"));
    }

    int activeBlockers = 0;
    int delayReleases = 0;

private:
    QStringList *m_log;
};

// Logs "wake+<minutes>" relative to the clock's current time, and "clear-wake".
class FakeWakeup : public WakeupControl
{
    Q_OBJECT
public:
    FakeWakeup(SyncClock *clock, QStringList *log)
        : m_clock(clock)
        , m_log(log)
    {
    }
    bool isWakeupAvailable() const override
    {
        return available;
    }
    void scheduleWakeup(const QDateTime &at) override
    {
        scheduled = at;
        m_log->append(QStringLiteral("wake+%1").arg(m_clock->now().secsTo(at) / 60.0));
    }
    void clearWakeup() override
    {
        scheduled = {};
        m_log->append(QStringLiteral("clear-wake"));
    }
    void setAvailable(bool a)
    {
        available = a;
        Q_EMIT wakeupAvailableChanged(a);
    }
    void fire()
    {
        scheduled = {};
        Q_EMIT wakeupFired();
    }

    bool available = true;
    QDateTime scheduled;

private:
    SyncClock *m_clock;
    QStringList *m_log;
};

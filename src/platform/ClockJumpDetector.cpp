// SPDX-License-Identifier: AGPL-3.0-or-later
#include "ClockJumpDetector.h"

#include "sync/SyncClock.h"

#include <QLoggingCategory>

#include <time.h>

Q_LOGGING_CATEGORY(lcClockJump, "sigmo.platform.clockjump")

namespace
{
qint64 readClockMs(clockid_t id)
{
    timespec ts{};
    if (clock_gettime(id, &ts) != 0) {
        return 0;
    }
    return qint64(ts.tv_sec) * 1000 + ts.tv_nsec / 1'000'000;
}
}

qint64 ClockJumpDetector::monotonicNowMs()
{
    return readClockMs(CLOCK_MONOTONIC);
}

qint64 ClockJumpDetector::boottimeNowMs()
{
#ifdef CLOCK_BOOTTIME
    return readClockMs(CLOCK_BOOTTIME);
#else
    return readClockMs(CLOCK_MONOTONIC);
#endif
}

ClockJumpDetector::ClockJumpDetector(SyncClock *clock, QObject *parent)
    : ClockJumpDetector(&ClockJumpDetector::monotonicNowMs, &ClockJumpDetector::boottimeNowMs, clock, parent)
{
}

ClockJumpDetector::ClockJumpDetector(Reader monotonic, Reader boottime, SyncClock *clock, QObject *parent)
    : QObject(parent)
    , m_monotonic(std::move(monotonic))
    , m_boottime(std::move(boottime))
    , m_timer((clock ? clock : SyncClock::system())->createTimer(this))
{
    m_baseOffset = offset();
    connect(m_timer, &SyncTimer::timeout, this, [this] {
        check();
        if (m_polling) {
            m_timer->start(m_pollMs);
        }
    });
}

void ClockJumpDetector::setThresholdMs(qint64 ms)
{
    m_thresholdMs = ms;
}

void ClockJumpDetector::setPollIntervalMs(qint64 ms)
{
    m_pollMs = std::max<qint64>(1000, ms);
    if (m_polling) {
        m_timer->start(m_pollMs);
    }
}

void ClockJumpDetector::setPolling(bool enabled)
{
    m_polling = enabled;
    if (enabled) {
        m_timer->start(m_pollMs);
    } else {
        m_timer->stop();
    }
}

bool ClockJumpDetector::isPolling() const
{
    return m_polling;
}

qint64 ClockJumpDetector::offset() const
{
    return m_boottime() - m_monotonic();
}

qint64 ClockJumpDetector::check()
{
    const qint64 current = offset();
    const qint64 slept = current - m_baseOffset;
    if (slept < m_thresholdMs) {
        return 0;
    }
    m_baseOffset = current;
    qCDebug(lcClockJump) << "system slept for" << slept << "ms";
    Q_EMIT sleepDetected(slept);
    return slept;
}

void ClockJumpDetector::rebase()
{
    m_baseOffset = offset();
}

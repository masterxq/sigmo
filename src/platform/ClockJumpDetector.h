// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>

#include <functional>

class SyncClock;
class SyncTimer;

// Detects a suspend without logind: CLOCK_BOOTTIME keeps counting during suspend, CLOCK_MONOTONIC does not, so a
// growing difference between both means the system slept for that long. Checks run on a coarse timer (which itself
// does not fire during suspend) and whenever check() is called, e.g. on any incoming platform event.
class ClockJumpDetector : public QObject
{
    Q_OBJECT
public:
    using Reader = std::function<qint64()>; // milliseconds

    // Reads CLOCK_MONOTONIC and CLOCK_BOOTTIME; the poll timer comes from clock (default SyncClock::system()).
    explicit ClockJumpDetector(SyncClock *clock = nullptr, QObject *parent = nullptr);
    ClockJumpDetector(Reader monotonic, Reader boottime, SyncClock *clock, QObject *parent = nullptr);

    // Differences below this are scheduling noise, not sleep. Default 3 s.
    void setThresholdMs(qint64 ms);
    // Default 60 s. Polling only costs while the system is awake anyway.
    void setPollIntervalMs(qint64 ms);
    void setPolling(bool enabled);
    bool isPolling() const;

    static qint64 monotonicNowMs();
    static qint64 boottimeNowMs();

public Q_SLOTS:
    // Returns the time slept since the previous check (0 if below the threshold) and emits sleepDetected.
    qint64 check();
    // Forgets sleep that happened so far, e.g. after a resume was already reported by logind.
    void rebase();

Q_SIGNALS:
    void sleepDetected(qint64 sleptMs);

private:
    qint64 offset() const;

    Reader m_monotonic;
    Reader m_boottime;
    SyncTimer *m_timer;
    qint64 m_baseOffset = 0;
    qint64 m_thresholdMs = 3'000;
    qint64 m_pollMs = 60'000;
    bool m_polling = false;
};

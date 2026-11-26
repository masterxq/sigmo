// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QDateTime>
#include <QObject>

// Single-shot timer that can be replaced by a virtual one in tests.
class SyncTimer : public QObject
{
    Q_OBJECT
public:
    using QObject::QObject;
    ~SyncTimer() override = default;

    // Starts or restarts the timer; it fires once after ms milliseconds of monotonic time.
    virtual void start(qint64 ms) = 0;
    virtual void stop() = 0;
    virtual bool isActive() const = 0;

Q_SIGNALS:
    void timeout();
};

// Time source for the scheduler and platform monitors.
class SyncClock
{
public:
    virtual ~SyncClock() = default;

    // Milliseconds of monotonic time. Does not advance while the system is suspended.
    virtual qint64 monotonicMs() const = 0;
    // Local wall clock time.
    virtual QDateTime now() const = 0;
    virtual SyncTimer *createTimer(QObject *parent) = 0;

    // Process-wide clock backed by QElapsedTimer, QDateTime and QTimer.
    static SyncClock *system();
};

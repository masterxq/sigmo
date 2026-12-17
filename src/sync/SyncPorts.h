// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QDateTime>
#include <QObject>

#include <memory>

// Shared vocabulary between the scheduler and the platform monitors.
namespace Sync
{
Q_NAMESPACE

enum class Network {
    Unknown, // no information; connecting is attempted
    Offline, // no usable route; no connection attempts
    Online,
};
Q_ENUM_NS(Network)

enum class Mode {
    Persistent, // keep the connection open while the system is awake
    Sparse, // fetch only at the wakeup interval while in the background
};
Q_ENUM_NS(Mode)

enum class Power {
    Unknown,
    External, // mains or charger
    Battery,
    Low,
    Critical,
};
Q_ENUM_NS(Power)
}

// Keeps the system from suspending while it exists (logind "block" inhibitor or nothing).
class SleepBlocker
{
public:
    virtual ~SleepBlocker() = default;
    SleepBlocker(const SleepBlocker &) = delete;
    SleepBlocker &operator=(const SleepBlocker &) = delete;

protected:
    SleepBlocker() = default;
};

// Access to the sleep machinery the scheduler needs.
class SleepControl
{
public:
    virtual ~SleepControl() = default;
    // Returns a blocker that keeps the system awake until it is destroyed. Never null.
    virtual std::unique_ptr<SleepBlocker> blockSleep(const QString &why) = 0;
    // Allows a pending suspend to continue (releases the delay inhibitor taken for it).
    virtual void releaseSleepDelay() = 0;
};

// Scheduled wakeup from suspend (PowerDevil) or any replacement.
class WakeupControl : public QObject
{
    Q_OBJECT
public:
    using QObject::QObject;
    ~WakeupControl() override = default;

    virtual bool isWakeupAvailable() const = 0;
    // Replaces any wakeup scheduled earlier by this object.
    virtual void scheduleWakeup(const QDateTime &at) = 0;
    virtual void clearWakeup() = 0;

Q_SIGNALS:
    void wakeupFired();
    void wakeupAvailableChanged(bool available);
};

// A run of background work handed out by a service that decides when applications work while the system sleeps
// (lull).
struct SyncRun {
    enum class Reason {
        Window, // a regular run
        Data, // data for us woke the system
        NetworkChange, // the system is about to sleep and the network a kept connection uses goes away
        Time, // the time set with RunControl::setTime()
    };
    quint64 id = 0;
    Reason reason = Reason::Window;
    // Time for the work in ms, 0 = no limit.
    qint64 budgetMs = 0;
};

// Background runs from such a service. While managed() the scheduler plans no wakeups of its own: the service
// thaws and runs the application at the granted interval and freezes it in between.
class RunControl : public QObject
{
    Q_OBJECT
public:
    using QObject::QObject;
    ~RunControl() override = default;

    // The service is there and decides when we run.
    virtual bool managed() const = 0;
    // Interval between two regular runs as granted, in ms; 0 = none.
    virtual qint64 intervalMs() const = 0;
    // What we ask for: the longest time between two runs in ms (0 = none) and whether incoming data should give a run.
    virtual void request(qint64 intervalMs, bool data) = 0;
    // The work of the run is over (also when it failed).
    virtual void done(quint64 run) = 0;
    // Asks for more time; returns the ms granted.
    virtual qint64 extend(quint64 run, qint64 ms) = 0;
    // A run at this time (invalid = none); replaces the time set before.
    virtual void setTime(const QDateTime &at) = 0;

Q_SIGNALS:
    void run(const SyncRun &run);
    // managed() or intervalMs() changed.
    void changed();
};

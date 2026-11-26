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

// SPDX-License-Identifier: AGPL-3.0-or-later
#include "SleepMonitor.h"

#include <QDBusConnectionInterface>
#include <QDBusMessage>
#include <QDBusPendingCallWatcher>
#include <QDBusPendingReply>
#include <QDBusServiceWatcher>
#include <QLoggingCategory>

#include <utility>

#include "log/LogCategories.h"

using namespace Qt::StringLiterals;

namespace
{
const QString Login1Service = u"org.freedesktop.login1"_s;
const QString Login1Path = u"/org/freedesktop/login1"_s;
const QString Login1Manager = u"org.freedesktop.login1.Manager"_s;
const QString InhibitWho = u"Sigmo"_s;
// Signals queued while the process was frozen are all delivered within this time after it thaws.
constexpr int SettleMs = 50;

class NoSleepBlocker : public SleepBlocker
{
};

// Holds a logind "block" inhibitor. The fd arrives asynchronously; if the blocker is gone by then, the reply's fd is
// simply dropped (and thereby closed).
class LogindSleepBlocker : public SleepBlocker
{
public:
    struct State {
        QDBusUnixFileDescriptor fd;
    };
    std::shared_ptr<State> state = std::make_shared<State>();
};

QDBusPendingCall inhibit(const QDBusConnection &bus, const QString &why, const QString &mode)
{
    auto msg = QDBusMessage::createMethodCall(Login1Service, Login1Path, Login1Manager, u"Inhibit"_s);
    msg << u"sleep"_s << InhibitWho << why << mode;
    return bus.asyncCall(msg, 5000);
}
}

SleepMonitor::SleepMonitor(QObject *parent)
    : SleepMonitor(QDBusConnection::systemBus(), parent)
{
}

SleepMonitor::SleepMonitor(const QDBusConnection &bus, QObject *parent)
    : QObject(parent)
    , m_bus(bus)
    , m_watcher(new QDBusServiceWatcher(Login1Service,
                                        m_bus,
                                        QDBusServiceWatcher::WatchForRegistration | QDBusServiceWatcher::WatchForUnregistration,
                                        this))
{
    m_failsafe.setSingleShot(true);
    m_failsafe.setInterval(2000);
    connect(&m_failsafe, &QTimer::timeout, this, [this] {
        qCDebug(lcSleep) << "releasing delay inhibitor after failsafe timeout";
        releaseSleepDelay();
    });
    m_settle.setSingleShot(true);
    m_settle.setInterval(SettleMs);
    connect(&m_settle, &QTimer::timeout, this, &SleepMonitor::reportSettled);
    connect(m_watcher, &QDBusServiceWatcher::serviceRegistered, this, &SleepMonitor::connectToLogind);
    connect(m_watcher, &QDBusServiceWatcher::serviceUnregistered, this, &SleepMonitor::disconnectFromLogind);

    if (m_bus.isConnected() && m_bus.interface() && m_bus.interface()->isServiceRegistered(Login1Service)) {
        connectToLogind();
    } else {
        qCInfo(lcSleep) << "logind not available, sleep is detected from clock jumps only";
    }
}

SleepMonitor::~SleepMonitor() = default;

bool SleepMonitor::isAvailable() const
{
    return m_available;
}

bool SleepMonitor::holdsDelayInhibitor() const
{
    return m_delayFd.isValid();
}

void SleepMonitor::setMaxDelayMs(int ms)
{
    m_failsafe.setInterval(ms);
}

void SleepMonitor::setAvailable(bool available)
{
    if (available != m_available) {
        m_available = available;
        Q_EMIT availableChanged(available);
    }
}

void SleepMonitor::connectToLogind()
{
    if (m_connected) {
        return;
    }
    m_connected = m_bus.connect(Login1Service, Login1Path, Login1Manager, u"PrepareForSleep"_s, this, SLOT(onPrepareForSleep(bool)));
    if (!m_connected) {
        qCWarning(lcSleep) << "cannot subscribe to PrepareForSleep:" << m_bus.lastError().message();
        return;
    }
    setAvailable(true);
    takeDelayInhibitor();
}

void SleepMonitor::disconnectFromLogind()
{
    if (m_connected) {
        m_bus.disconnect(Login1Service, Login1Path, Login1Manager, u"PrepareForSleep"_s, this, SLOT(onPrepareForSleep(bool)));
        m_connected = false;
    }
    ++m_delayRequest;
    m_delayFd = QDBusUnixFileDescriptor();
    m_failsafe.stop();
    m_settle.stop();
    m_sleeping = false;
    m_wokeMeanwhile = false;
    setAvailable(false);
}

void SleepMonitor::takeDelayInhibitor()
{
    if (!m_available || m_delayFd.isValid()) {
        return;
    }
    const quint64 request = ++m_delayRequest;
    auto *watcher = new QDBusPendingCallWatcher(inhibit(m_bus, u"Closing the connection before sleep"_s, u"delay"_s), this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this, [this, request](QDBusPendingCallWatcher *w) {
        w->deleteLater();
        QDBusPendingReply<QDBusUnixFileDescriptor> reply = *w;
        if (reply.isError()) {
            qCWarning(lcSleep) << "delay inhibitor refused:" << reply.error().message();
            return;
        }
        // A sleep that started meanwhile must not be delayed by a late inhibitor.
        if (request != m_delayRequest || m_sleeping) {
            return;
        }
        m_delayFd = reply.argumentAt<0>();
        qCDebug(lcSleep) << "delay inhibitor taken";
    });
}

void SleepMonitor::onPrepareForSleep(bool start)
{
    // The inhibitors follow logind at once; the report waits for signals queued behind this one.
    if (start) {
        qCDebug(lcSleep) << "PrepareForSleep(true)";
        m_sleeping = true;
        if (m_delayFd.isValid()) {
            m_failsafe.start();
        }
    } else {
        qCDebug(lcSleep) << "PrepareForSleep(false)";
        m_sleeping = false;
        m_wokeMeanwhile = true;
        m_failsafe.stop();
        takeDelayInhibitor();
    }
    m_settle.start();
}

void SleepMonitor::reportSettled()
{
    const bool woke = std::exchange(m_wokeMeanwhile, false);
    if (m_sleeping) {
        if (!m_reportedSleeping) {
            m_reportedSleeping = true;
            Q_EMIT aboutToSleep();
        } else {
            // Woke and went back to sleep before anyone heard of it: there is nothing to prepare.
            releaseSleepDelay();
        }
    } else if (m_reportedSleeping || woke) {
        m_reportedSleeping = false;
        Q_EMIT resumed();
    }
}

void SleepMonitor::releaseSleepDelay()
{
    m_failsafe.stop();
    if (!m_sleeping || !m_delayFd.isValid()) {
        return;
    }
    qCDebug(lcSleep) << "releasing delay inhibitor";
    m_delayFd = QDBusUnixFileDescriptor();
}

std::unique_ptr<SleepBlocker> SleepMonitor::blockSleep(const QString &why)
{
    if (!m_available) {
        return std::make_unique<NoSleepBlocker>();
    }
    auto blocker = std::make_unique<LogindSleepBlocker>();
    std::weak_ptr<LogindSleepBlocker::State> weak = blocker->state;
    auto *watcher = new QDBusPendingCallWatcher(inhibit(m_bus, why, u"block"_s), this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this, [weak](QDBusPendingCallWatcher *w) {
        w->deleteLater();
        QDBusPendingReply<QDBusUnixFileDescriptor> reply = *w;
        if (reply.isError()) {
            qCWarning(lcSleep) << "block inhibitor refused:" << reply.error().message();
            return;
        }
        if (auto state = weak.lock()) {
            state->fd = reply.argumentAt<0>();
        }
    });
    return blocker;
}

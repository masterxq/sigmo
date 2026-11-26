// SPDX-License-Identifier: AGPL-3.0-or-later
#include "WakeupScheduler.h"

#include <QDBusConnectionInterface>
#include <QDBusMessage>
#include <QDBusObjectPath>
#include <QDBusPendingCallWatcher>
#include <QDBusPendingReply>
#include <QDBusServiceWatcher>
#include <QLoggingCategory>

Q_LOGGING_CATEGORY(lcWakeup, "sigmo.platform.wakeup")

using namespace Qt::StringLiterals;

namespace
{
const QString PowerDevilService = u"org.kde.Solid.PowerManagement"_s;
const QString PowerDevilPath = u"/org/kde/Solid/PowerManagement"_s;
const QString PowerDevilInterface = u"org.kde.Solid.PowerManagement"_s;
}

WakeupScheduler::WakeupScheduler(QObject *parent)
    : WakeupScheduler(QDBusConnection::sessionBus(), parent)
{
}

WakeupScheduler::WakeupScheduler(const QDBusConnection &bus, QObject *parent)
    : WakeupControl(parent)
    , m_bus(bus)
    , m_watcher(new QDBusServiceWatcher(PowerDevilService,
                                        m_bus,
                                        QDBusServiceWatcher::WatchForRegistration | QDBusServiceWatcher::WatchForUnregistration,
                                        this))
{
    m_registered = m_bus.registerObject(QLatin1String(ObjectPath), this, QDBusConnection::ExportScriptableSlots);
    if (!m_registered) {
        qCWarning(lcWakeup) << "cannot export wakeup callback object:" << m_bus.lastError().message();
        return;
    }
    connect(m_watcher, &QDBusServiceWatcher::serviceRegistered, this, [this] {
        // A restarted PowerDevil has forgotten our wakeup.
        m_cookie = 0;
        probe();
    });
    connect(m_watcher, &QDBusServiceWatcher::serviceUnregistered, this, [this] {
        m_cookie = 0;
        setAvailable(false);
    });
    if (m_bus.isConnected() && m_bus.interface() && m_bus.interface()->isServiceRegistered(PowerDevilService)) {
        probe();
    } else {
        qCInfo(lcWakeup) << "PowerDevil not running, no scheduled wakeups";
    }
}

WakeupScheduler::~WakeupScheduler()
{
    if (m_cookie != 0) {
        sendClear(m_cookie);
    }
    if (m_registered) {
        m_bus.unregisterObject(QLatin1String(ObjectPath));
    }
}

bool WakeupScheduler::isWakeupAvailable() const
{
    return m_available;
}

QDateTime WakeupScheduler::scheduledAt() const
{
    return m_target;
}

uint WakeupScheduler::cookie() const
{
    return m_cookie;
}

void WakeupScheduler::setAvailable(bool available)
{
    if (available != m_available) {
        m_available = available;
        qCInfo(lcWakeup) << "scheduled wakeups" << (available ? "available" : "unavailable");
        Q_EMIT wakeupAvailableChanged(available);
    }
}

void WakeupScheduler::probe()
{
    auto msg = QDBusMessage::createMethodCall(PowerDevilService, PowerDevilPath, u"org.freedesktop.DBus.Introspectable"_s, u"Introspect"_s);
    auto *watcher = new QDBusPendingCallWatcher(m_bus.asyncCall(msg, 5000), this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this, [this](QDBusPendingCallWatcher *w) {
        w->deleteLater();
        QDBusPendingReply<QString> reply = *w;
        const bool ok = !reply.isError() && reply.value().contains("\"scheduleWakeup\""_L1);
        if (!ok) {
            qCInfo(lcWakeup) << "PowerDevil has no scheduleWakeup" << (reply.isError() ? reply.error().message() : QString());
        }
        setAvailable(ok);
        if (ok && m_target.isValid() && m_cookie == 0) {
            sendSchedule();
        }
    });
}

void WakeupScheduler::scheduleWakeup(const QDateTime &at)
{
    m_target = at;
    if (m_cookie != 0) {
        sendClear(std::exchange(m_cookie, 0));
    }
    if (m_available && m_target.isValid()) {
        sendSchedule();
    }
}

void WakeupScheduler::clearWakeup()
{
    m_target = {};
    ++m_request;
    if (m_cookie != 0) {
        sendClear(std::exchange(m_cookie, 0));
    }
}

void WakeupScheduler::sendSchedule()
{
    const quint64 request = ++m_request;
    // PowerDevil rejects times in the past; the timestamp has a resolution of one second.
    const qint64 secs = std::max(m_target.toSecsSinceEpoch(), QDateTime::currentSecsSinceEpoch() + 1);
    auto msg = QDBusMessage::createMethodCall(PowerDevilService, PowerDevilPath, PowerDevilInterface, u"scheduleWakeup"_s);
    msg << m_bus.baseService() << QVariant::fromValue(QDBusObjectPath(QLatin1String(ObjectPath))) << quint64(secs);
    auto *watcher = new QDBusPendingCallWatcher(m_bus.asyncCall(msg, 5000), this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this, [this, request, secs](QDBusPendingCallWatcher *w) {
        w->deleteLater();
        QDBusPendingReply<uint> reply = *w;
        if (reply.isError()) {
            const auto type = reply.error().type();
            qCWarning(lcWakeup) << "scheduleWakeup failed:" << reply.error().name() << reply.error().message();
            if (type == QDBusError::UnknownMethod || type == QDBusError::ServiceUnknown || type == QDBusError::UnknownObject) {
                setAvailable(false);
            }
            Q_EMIT scheduleFailed(reply.error().message());
            return;
        }
        const uint cookie = reply.value();
        if (request != m_request) {
            // Superseded meanwhile.
            sendClear(cookie);
            return;
        }
        m_cookie = cookie;
        qCDebug(lcWakeup) << "wakeup scheduled at" << QDateTime::fromSecsSinceEpoch(secs) << "cookie" << cookie;
    });
}

void WakeupScheduler::sendClear(uint cookie)
{
    auto msg = QDBusMessage::createMethodCall(PowerDevilService, PowerDevilPath, PowerDevilInterface, u"clearWakeup"_s);
    msg << int(cookie);
    m_bus.send(msg);
}

void WakeupScheduler::wakeupCallback(int cookie)
{
    if (m_cookie == 0 || cookie != int(m_cookie)) {
        qCDebug(lcWakeup) << "ignoring stale wakeup callback" << cookie;
        return;
    }
    qCDebug(lcWakeup) << "wakeup callback" << cookie;
    m_cookie = 0;
    m_target = {};
    Q_EMIT wakeupFired();
}

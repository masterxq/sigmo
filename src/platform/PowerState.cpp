// SPDX-License-Identifier: AGPL-3.0-or-later
#include "PowerState.h"

#include <QDBusConnectionInterface>
#include <QDBusMessage>
#include <QDBusPendingCallWatcher>
#include <QDBusPendingReply>
#include <QDBusServiceWatcher>
#include <QDBusVariant>
#include <QLoggingCategory>

Q_LOGGING_CATEGORY(lcPower, "sigmo.platform.power")

using namespace Qt::StringLiterals;

namespace
{
const QString UPowerService = u"org.freedesktop.UPower"_s;
const QString UPowerPath = u"/org/freedesktop/UPower"_s;
const QString UPowerInterface = u"org.freedesktop.UPower"_s;
const QString DisplayDevicePath = u"/org/freedesktop/UPower/devices/DisplayDevice"_s;
const QString DeviceInterface = u"org.freedesktop.UPower.Device"_s;
const QString PropertiesInterface = u"org.freedesktop.DBus.Properties"_s;
constexpr uint UpDeviceKindBattery = 2;
}

PowerState::PowerState(QObject *parent)
    : PowerState(QDBusConnection::systemBus(), parent)
{
}

PowerState::PowerState(const QDBusConnection &bus, QObject *parent)
    : QObject(parent)
    , m_bus(bus)
    , m_watcher(new QDBusServiceWatcher(UPowerService,
                                        m_bus,
                                        QDBusServiceWatcher::WatchForRegistration | QDBusServiceWatcher::WatchForUnregistration,
                                        this))
{
    connect(m_watcher, &QDBusServiceWatcher::serviceRegistered, this, &PowerState::refresh);
    connect(m_watcher, &QDBusServiceWatcher::serviceUnregistered, this, [this] {
        m_available = false;
        update();
    });
    for (const QString &path : {UPowerPath, DisplayDevicePath}) {
        m_bus.connect(UPowerService,
                      path,
                      PropertiesInterface,
                      u"PropertiesChanged"_s,
                      this,
                      SLOT(onPropertiesChanged(QString, QVariantMap, QStringList)));
    }
    refresh();
}

Sync::Power PowerState::level() const
{
    return m_level;
}

double PowerState::percentage() const
{
    return m_percentage;
}

bool PowerState::onBattery() const
{
    return m_onBattery;
}

void PowerState::setThresholds(double low, double critical)
{
    m_low = low;
    m_critical = critical;
    update();
}

Sync::Power PowerState::classify(bool hasBattery, bool onBattery, double percentage, uint warningLevel, double low, double critical)
{
    if (!hasBattery) {
        return onBattery ? Sync::Power::Battery : Sync::Power::External;
    }
    if (!onBattery) {
        return Sync::Power::External;
    }
    if (warningLevel >= 4 || percentage <= critical) {
        return Sync::Power::Critical;
    }
    if (warningLevel == 3 || percentage <= low) {
        return Sync::Power::Low;
    }
    return Sync::Power::Battery;
}

void PowerState::refresh()
{
    if (!m_bus.isConnected() || !m_bus.interface() || !m_bus.interface()->isServiceRegistered(UPowerService)) {
        m_available = false;
        update();
        return;
    }
    auto getAll = [this](const QString &path, const QString &iface, auto apply) {
        auto msg = QDBusMessage::createMethodCall(UPowerService, path, PropertiesInterface, u"GetAll"_s);
        msg << iface;
        auto *watcher = new QDBusPendingCallWatcher(m_bus.asyncCall(msg, 5000), this);
        connect(watcher, &QDBusPendingCallWatcher::finished, this, [this, apply](QDBusPendingCallWatcher *w) {
            w->deleteLater();
            QDBusPendingReply<QVariantMap> reply = *w;
            if (reply.isError()) {
                qCDebug(lcPower) << "UPower query failed:" << reply.error().message();
                return;
            }
            m_available = true;
            apply(reply.value());
            update();
        });
    };
    getAll(UPowerPath, UPowerInterface, [this](const QVariantMap &props) {
        m_onBattery = props.value(u"OnBattery"_s).toBool();
    });
    getAll(DisplayDevicePath, DeviceInterface, [this](const QVariantMap &props) {
        m_hasBattery = props.value(u"IsPresent"_s).toBool() && props.value(u"Type"_s).toUInt() == UpDeviceKindBattery;
        m_percentage = props.value(u"Percentage"_s).toDouble();
        m_warningLevel = props.value(u"WarningLevel"_s).toUInt();
    });
}

void PowerState::onPropertiesChanged(const QString &interface, const QVariantMap &changed, const QStringList &invalidated)
{
    Q_UNUSED(invalidated)
    if (interface == UPowerInterface) {
        if (changed.contains(u"OnBattery"_s)) {
            m_onBattery = changed.value(u"OnBattery"_s).toBool();
        }
    } else if (interface == DeviceInterface) {
        if (changed.contains(u"Percentage"_s)) {
            m_percentage = changed.value(u"Percentage"_s).toDouble();
        }
        if (changed.contains(u"WarningLevel"_s)) {
            m_warningLevel = changed.value(u"WarningLevel"_s).toUInt();
        }
        if (changed.contains(u"IsPresent"_s)) {
            m_hasBattery = changed.value(u"IsPresent"_s).toBool();
        }
    } else {
        return;
    }
    update();
}

void PowerState::update()
{
    const Sync::Power level =
        m_available ? classify(m_hasBattery, m_onBattery, m_percentage, m_warningLevel, m_low, m_critical) : Sync::Power::Unknown;
    if (level != m_level) {
        qCDebug(lcPower) << "power level" << m_level << "->" << level;
        m_level = level;
        Q_EMIT levelChanged(level);
    }
}

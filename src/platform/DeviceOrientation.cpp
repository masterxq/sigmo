// SPDX-License-Identifier: AGPL-3.0-or-later
#include "DeviceOrientation.h"

#include "log/LogCategories.h"

#include <QDBusMessage>
#include <QDBusPendingCallWatcher>
#include <QDBusPendingReply>
#include <QDBusVariant>

using namespace Qt::StringLiterals;

namespace
{
const QString Service = u"net.hadess.SensorProxy"_s;
const QString Path = u"/net/hadess/SensorProxy"_s;
const QString Interface = u"net.hadess.SensorProxy"_s;
const QString Properties = u"org.freedesktop.DBus.Properties"_s;
}

DeviceOrientation::DeviceOrientation(QObject *parent)
    : DeviceOrientation(QDBusConnection::systemBus(), parent)
{
}

DeviceOrientation::DeviceOrientation(const QDBusConnection &bus, QObject *parent)
    : QObject(parent)
    , m_bus(bus)
{
}

DeviceOrientation::~DeviceOrientation()
{
    release();
}

int DeviceOrientation::degreesOf(const QString &orientation)
{
    if (orientation == "normal"_L1)
        return 0;
    if (orientation == "left-up"_L1)
        return 90;
    if (orientation == "bottom-up"_L1)
        return 180;
    if (orientation == "right-up"_L1)
        return 270;
    return -1;
}

void DeviceOrientation::setActive(bool active)
{
    if (active == m_active)
        return;
    m_active = active;
    if (active)
        claim();
    else
        release();
}

void DeviceOrientation::claim()
{
    if (!m_bus.isConnected())
        return;
    auto msg = QDBusMessage::createMethodCall(Service, Path, Properties, u"Get"_s);
    msg << Interface << u"HasAccelerometer"_s;
    auto *watcher = new QDBusPendingCallWatcher(m_bus.asyncCall(msg, 5000), this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this, [this](QDBusPendingCallWatcher *w) {
        w->deleteLater();
        QDBusPendingReply<QDBusVariant> reply = *w;
        if (reply.isError() || !reply.value().variant().toBool()) {
            qCDebug(lcCall) << "no accelerometer:" << (reply.isError() ? reply.error().name() : u"none"_s);
            return;
        }
        if (!m_active || m_claimed)
            return;
        m_bus.connect(Service, Path, Properties, u"PropertiesChanged"_s, this,
                      SLOT(onPropertiesChanged(QString, QVariantMap, QStringList)));
        m_bus.call(QDBusMessage::createMethodCall(Service, Path, Interface, u"ClaimAccelerometer"_s), QDBus::NoBlock);
        m_claimed = true;
        auto get = QDBusMessage::createMethodCall(Service, Path, Properties, u"Get"_s);
        get << Interface << u"AccelerometerOrientation"_s;
        auto *now = new QDBusPendingCallWatcher(m_bus.asyncCall(get, 5000), this);
        connect(now, &QDBusPendingCallWatcher::finished, this, [this](QDBusPendingCallWatcher *w) {
            w->deleteLater();
            QDBusPendingReply<QDBusVariant> reply = *w;
            if (!reply.isError())
                apply(reply.value().variant().toString());
        });
        qCInfo(lcCall) << "accelerometer claimed";
    });
}

void DeviceOrientation::release()
{
    if (!m_claimed)
        return;
    m_claimed = false;
    m_bus.disconnect(Service, Path, Properties, u"PropertiesChanged"_s, this,
                     SLOT(onPropertiesChanged(QString, QVariantMap, QStringList)));
    m_bus.call(QDBusMessage::createMethodCall(Service, Path, Interface, u"ReleaseAccelerometer"_s), QDBus::NoBlock);
    qCInfo(lcCall) << "accelerometer released";
}

void DeviceOrientation::onPropertiesChanged(const QString &interface, const QVariantMap &changed, const QStringList &)
{
    if (interface == Interface && m_claimed && changed.contains(u"AccelerometerOrientation"_s))
        apply(changed.value(u"AccelerometerOrientation"_s).toString());
}

void DeviceOrientation::apply(const QString &orientation)
{
    // Lying flat says nothing about up and down: the last orientation stays.
    const int d = degreesOf(orientation);
    if (d < 0 || d == degrees())
        return;
    m_degrees.store(d, std::memory_order_relaxed);
    qCInfo(lcCall) << "device orientation" << d;
    Q_EMIT changed();
}

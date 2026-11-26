// SPDX-License-Identifier: AGPL-3.0-or-later
#include "LauncherBadge.h"

#include <QDBusMessage>
#include <QVariantMap>

using namespace Qt::StringLiterals;

LauncherBadge::LauncherBadge(QObject *parent)
    : LauncherBadge(u"org.sigmo.Sigmo"_s, QDBusConnection::sessionBus(), parent)
{
}

LauncherBadge::LauncherBadge(const QString &desktopId, const QDBusConnection &bus, QObject *parent)
    : QObject(parent)
    , m_bus(bus)
    , m_appUri(u"application://"_s + desktopId + u".desktop"_s)
{
}

int LauncherBadge::count() const
{
    return m_count;
}

QString LauncherBadge::appUri() const
{
    return m_appUri;
}

void LauncherBadge::setCount(int count)
{
    count = std::max(0, count);
    if (count == m_count) {
        return;
    }
    m_count = count;
    publish();
}

void LauncherBadge::publish()
{
    auto signal = QDBusMessage::createSignal(QLatin1String(ObjectPath), u"com.canonical.Unity.LauncherEntry"_s, u"Update"_s);
    const QVariantMap properties{
        {u"count"_s, qint64(m_count)},
        {u"count-visible"_s, m_count > 0},
    };
    signal << m_appUri << properties;
    m_bus.send(signal);
}

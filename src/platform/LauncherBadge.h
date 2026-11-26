// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QDBusConnection>
#include <QObject>

// Unread counter on the launcher icon via the com.canonical.Unity.LauncherEntry protocol (Update signal), which the
// Plasma task manager understands.
class LauncherBadge : public QObject
{
    Q_OBJECT
public:
    static constexpr auto ObjectPath = "/org/sigmo/Sigmo/UnityLauncher";

    explicit LauncherBadge(QObject *parent = nullptr);
    LauncherBadge(const QString &desktopId, const QDBusConnection &bus, QObject *parent = nullptr);

    int count() const;
    QString appUri() const;

public Q_SLOTS:
    void setCount(int count);
    // Sends the current state again (e.g. after a launcher restarted).
    void publish();

private:
    QDBusConnection m_bus;
    QString m_appUri;
    int m_count = 0;
};

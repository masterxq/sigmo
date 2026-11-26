// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "sync/SyncPorts.h"

#include <QDBusConnection>
#include <QObject>

class QDBusServiceWatcher;

// Battery and charger state from UPower (OnBattery, DisplayDevice Percentage/WarningLevel), used to stretch the
// wakeup interval. Without UPower the level is Unknown.
class PowerState : public QObject
{
    Q_OBJECT
    Q_PROPERTY(Sync::Power level READ level NOTIFY levelChanged)
    Q_PROPERTY(double percentage READ percentage NOTIFY levelChanged)
    Q_PROPERTY(bool onBattery READ onBattery NOTIFY levelChanged)

public:
    explicit PowerState(QObject *parent = nullptr);
    PowerState(const QDBusConnection &bus, QObject *parent = nullptr);

    Sync::Power level() const;
    double percentage() const;
    bool onBattery() const;

    // Percentages at or below these count as Low / Critical when UPower gives no warning level.
    void setThresholds(double low, double critical);

    // UPower WarningLevel: 1 none, 2 discharging (UPS), 3 low, 4 critical, 5 action.
    static Sync::Power classify(bool hasBattery, bool onBattery, double percentage, uint warningLevel, double low = 20, double critical = 5);

public Q_SLOTS:
    void refresh();

Q_SIGNALS:
    void levelChanged(Sync::Power level);

private Q_SLOTS:
    void onPropertiesChanged(const QString &interface, const QVariantMap &changed, const QStringList &invalidated);

private:
    void update();

    QDBusConnection m_bus;
    QDBusServiceWatcher *m_watcher;
    bool m_available = false;
    bool m_hasBattery = false;
    bool m_onBattery = false;
    double m_percentage = 0;
    uint m_warningLevel = 0;
    double m_low = 20;
    double m_critical = 5;
    Sync::Power m_level = Sync::Power::Unknown;
};

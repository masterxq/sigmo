// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QDBusConnection>
#include <QObject>
#include <QVariantMap>

#include <atomic>

// How the device is held, from the accelerometer of iio-sensor-proxy (net.hadess.SensorProxy on the system bus), the
// sensor the shell turns the screen with. A camera picture is upright for the other side only when turned by the
// device's rotation, also when the screen does not turn (rotation locked).
//
// The accelerometer is claimed only while active (a camera runs). Without the service or an accelerometer the device
// counts as held in its natural orientation.
class DeviceOrientation : public QObject
{
    Q_OBJECT
public:
    // bus defaults to the system bus; tests pass a private one.
    explicit DeviceOrientation(QObject *parent = nullptr);
    DeviceOrientation(const QDBusConnection &bus, QObject *parent = nullptr);
    ~DeviceOrientation() override;

    // Clockwise rotation of the device from its natural orientation: 0, 90 (left side up), 180, 270 (right side up).
    // Any thread.
    int degrees() const { return m_degrees.load(std::memory_order_relaxed); }
    void setActive(bool active);
    bool active() const { return m_active; }

    // iio-sensor-proxy's AccelerometerOrientation as degrees; -1 for "undefined" (lying flat, unknown).
    static int degreesOf(const QString &orientation);

Q_SIGNALS:
    void changed();

private Q_SLOTS:
    void onPropertiesChanged(const QString &interface, const QVariantMap &changed, const QStringList &invalidated);

private:
    void claim();
    void release();
    void apply(const QString &orientation);

    QDBusConnection m_bus;
    bool m_active = false;
    bool m_claimed = false;
    std::atomic<int> m_degrees{0};
};

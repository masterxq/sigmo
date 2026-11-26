// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "sync/SyncPorts.h"

#include <QObject>

#include <functional>

class SyncClock;
class SyncTimer;

// Network state for the scheduler. Uses QNetworkInformation (NetworkManager backend on Plasma Mobile) for
// reachability, transport medium and metering. Without a backend it probes on its own for a default route
// (/proc/net/route, /proc/net/ipv6_route) - no traffic - every 10 min, stretching to 30 min while nothing changes.
//
// Mapping: Online -> Online, Site (e.g. captive portal or failed connectivity check) -> Online (connecting is tried,
// failures back off), Local/Disconnected -> Offline, Unknown -> Unknown.
class NetworkMonitor : public QObject
{
    Q_OBJECT
    Q_PROPERTY(Sync::Network network READ network NOTIFY networkChanged)
    Q_PROPERTY(bool online READ isOnline NOTIFY networkChanged)
    Q_PROPERTY(Medium medium READ medium NOTIFY mediumChanged)
    Q_PROPERTY(bool metered READ isMetered NOTIFY meteredChanged)
    Q_PROPERTY(bool hasBackend READ hasBackend CONSTANT)

public:
    enum class Medium { Unknown, Ethernet, WiFi, Cellular, Bluetooth };
    Q_ENUM(Medium)

    enum class Source {
        Auto, // QNetworkInformation if a backend loads, else own probe
        ProbeOnly, // own probe only (tests, or systems with a broken backend)
    };

    // Returns true if a usable route exists.
    using Probe = std::function<bool()>;

    explicit NetworkMonitor(QObject *parent = nullptr);
    NetworkMonitor(Source source, Probe probe, SyncClock *clock, QObject *parent = nullptr);

    Sync::Network network() const;
    bool isOnline() const;
    Medium medium() const;
    bool isMetered() const;
    bool hasBackend() const;

    // Probe interval bounds (own probe only). Defaults 10 and 30 minutes; each unchanged result multiplies by 1.5.
    void setProbeIntervals(qint64 minMs, qint64 maxMs);
    qint64 currentProbeIntervalMs() const;

    // Default probe: is there a default route for IPv4 or IPv6?
    static bool hasDefaultRoute();

public Q_SLOTS:
    // Probes right away (own probe only), e.g. after resume or a failed connection.
    void recheck();

Q_SIGNALS:
    void networkChanged(Sync::Network network);
    void mediumChanged(NetworkMonitor::Medium medium);
    void meteredChanged(bool metered);
    // Any change of reachability, medium or metering; the scheduler retries a failed connection on it.
    void changed();

private:
    void setupBackend();
    void runProbe();
    void setNetwork(Sync::Network network);
    void setMedium(Medium medium);
    void setMetered(bool metered);

    Probe m_probe;
    SyncTimer *m_probeTimer = nullptr;
    bool m_backend = false;
    Sync::Network m_network = Sync::Network::Unknown;
    Medium m_medium = Medium::Unknown;
    bool m_metered = false;
    qint64 m_minProbeMs = 10 * 60'000;
    qint64 m_maxProbeMs = 30 * 60'000;
    qint64 m_probeMs = 10 * 60'000;
};

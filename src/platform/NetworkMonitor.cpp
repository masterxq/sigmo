// SPDX-License-Identifier: AGPL-3.0-or-later
#include "NetworkMonitor.h"

#include "sync/SyncClock.h"

#include <QFile>
#include <QLoggingCategory>
#include <QNetworkInformation>

Q_LOGGING_CATEGORY(lcNetwork, "sigmo.platform.network")

using namespace Qt::StringLiterals;

namespace
{
Sync::Network fromReachability(QNetworkInformation::Reachability r)
{
    switch (r) {
    case QNetworkInformation::Reachability::Online:
    case QNetworkInformation::Reachability::Site:
        return Sync::Network::Online;
    case QNetworkInformation::Reachability::Local:
    case QNetworkInformation::Reachability::Disconnected:
        return Sync::Network::Offline;
    case QNetworkInformation::Reachability::Unknown:
        break;
    }
    return Sync::Network::Unknown;
}

NetworkMonitor::Medium fromTransport(QNetworkInformation::TransportMedium m)
{
    switch (m) {
    case QNetworkInformation::TransportMedium::Ethernet:
        return NetworkMonitor::Medium::Ethernet;
    case QNetworkInformation::TransportMedium::WiFi:
        return NetworkMonitor::Medium::WiFi;
    case QNetworkInformation::TransportMedium::Cellular:
        return NetworkMonitor::Medium::Cellular;
    case QNetworkInformation::TransportMedium::Bluetooth:
        return NetworkMonitor::Medium::Bluetooth;
    case QNetworkInformation::TransportMedium::Unknown:
        break;
    }
    return NetworkMonitor::Medium::Unknown;
}

// /proc/net/route: "Iface Destination Gateway Flags ..." with hex fields; default route has destination 00000000.
bool ipv4DefaultRoute()
{
    QFile f(u"/proc/net/route"_s);
    if (!f.open(QIODevice::ReadOnly)) {
        return false;
    }
    f.readLine(); // header
    while (!f.atEnd()) {
        const auto fields = f.readLine().simplified().split(' ');
        if (fields.size() < 4 || fields[0] == "lo") {
            continue;
        }
        bool ok = false;
        const uint flags = fields[3].toUInt(&ok, 16);
        constexpr uint RtfUp = 0x1;
        if (fields[1] == "00000000" && ok && (flags & RtfUp)) {
            return true;
        }
    }
    return false;
}

// /proc/net/ipv6_route: "dest destlen src srclen nexthop metric refcnt use flags iface"; default is ::/0.
bool ipv6DefaultRoute()
{
    QFile f(u"/proc/net/ipv6_route"_s);
    if (!f.open(QIODevice::ReadOnly)) {
        return false;
    }
    while (!f.atEnd()) {
        const auto fields = f.readLine().simplified().split(' ');
        if (fields.size() < 10 || fields[9] == "lo") {
            continue;
        }
        bool ok = false;
        const uint flags = fields[8].toUInt(&ok, 16);
        constexpr uint RtfUp = 0x1;
        constexpr uint RtfReject = 0x200;
        if (fields[0] == QByteArray(32, '0') && fields[1] == "00" && ok && (flags & RtfUp) && !(flags & RtfReject)) {
            return true;
        }
    }
    return false;
}
}

bool NetworkMonitor::hasDefaultRoute()
{
    return ipv4DefaultRoute() || ipv6DefaultRoute();
}

NetworkMonitor::NetworkMonitor(QObject *parent)
    : NetworkMonitor(Source::Auto, &NetworkMonitor::hasDefaultRoute, nullptr, parent)
{
}

NetworkMonitor::NetworkMonitor(Source source, Probe probe, SyncClock *clock, QObject *parent)
    : QObject(parent)
    , m_probe(probe ? std::move(probe) : Probe(&NetworkMonitor::hasDefaultRoute))
{
    if (source == Source::Auto) {
        setupBackend();
    }
    if (!m_backend) {
        qCInfo(lcNetwork) << "no network information backend, probing for a default route";
        m_probeTimer = (clock ? clock : SyncClock::system())->createTimer(this);
        connect(m_probeTimer, &SyncTimer::timeout, this, &NetworkMonitor::runProbe);
        runProbe();
    }
}

void NetworkMonitor::setupBackend()
{
    if (!QNetworkInformation::loadBackendByFeatures(QNetworkInformation::Feature::Reachability)) {
        return;
    }
    auto *info = QNetworkInformation::instance();
    if (!info) {
        return;
    }
    m_backend = true;
    qCInfo(lcNetwork) << "network information backend:" << info->backendName();
    connect(info, &QNetworkInformation::reachabilityChanged, this, [this](QNetworkInformation::Reachability r) {
        setNetwork(fromReachability(r));
    });
    connect(info, &QNetworkInformation::transportMediumChanged, this, [this](QNetworkInformation::TransportMedium m) {
        setMedium(fromTransport(m));
    });
    connect(info, &QNetworkInformation::isMeteredChanged, this, &NetworkMonitor::setMetered);
    m_network = fromReachability(info->reachability());
    m_medium = fromTransport(info->transportMedium());
    m_metered = info->isMetered();
}

Sync::Network NetworkMonitor::network() const
{
    return m_network;
}

bool NetworkMonitor::isOnline() const
{
    return m_network == Sync::Network::Online;
}

NetworkMonitor::Medium NetworkMonitor::medium() const
{
    return m_medium;
}

bool NetworkMonitor::isMetered() const
{
    return m_metered;
}

bool NetworkMonitor::hasBackend() const
{
    return m_backend;
}

void NetworkMonitor::setProbeIntervals(qint64 minMs, qint64 maxMs)
{
    m_minProbeMs = std::max<qint64>(1000, minMs);
    m_maxProbeMs = std::max(m_minProbeMs, maxMs);
    m_probeMs = m_minProbeMs;
    if (m_probeTimer) {
        m_probeTimer->start(m_probeMs);
    }
}

qint64 NetworkMonitor::currentProbeIntervalMs() const
{
    return m_probeMs;
}

void NetworkMonitor::recheck()
{
    if (!m_backend) {
        runProbe();
    }
}

void NetworkMonitor::runProbe()
{
    const Sync::Network result = m_probe() ? Sync::Network::Online : Sync::Network::Offline;
    if (result != m_network) {
        m_probeMs = m_minProbeMs;
        setNetwork(result);
    } else {
        m_probeMs = std::min<qint64>(m_maxProbeMs, m_probeMs * 3 / 2);
    }
    m_probeTimer->start(m_probeMs);
}

void NetworkMonitor::setNetwork(Sync::Network network)
{
    if (network == m_network) {
        return;
    }
    qCDebug(lcNetwork) << "network" << m_network << "->" << network;
    m_network = network;
    Q_EMIT networkChanged(network);
    Q_EMIT changed();
}

void NetworkMonitor::setMedium(Medium medium)
{
    if (medium == m_medium) {
        return;
    }
    m_medium = medium;
    Q_EMIT mediumChanged(medium);
    Q_EMIT changed();
}

void NetworkMonitor::setMetered(bool metered)
{
    if (metered == m_metered) {
        return;
    }
    m_metered = metered;
    Q_EMIT meteredChanged(metered);
    Q_EMIT changed();
}

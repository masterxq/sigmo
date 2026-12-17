// SPDX-License-Identifier: AGPL-3.0-or-later
#include "SyncScheduler.h"

#include "SyncClock.h"
#include "bridge/CoreBackend.h"

#include <QLoggingCategory>

#include <algorithm>
#include <utility>

#include "log/LogCategories.h"

using namespace Qt::StringLiterals;

namespace
{
constexpr qint64 MinLeadMs = 1'000;
constexpr qint64 PlannedWakeupMarginMs = 5'000;
}

SyncScheduler::SyncScheduler(CoreBackend *core,
                             SleepControl *sleep,
                             WakeupControl *wakeup,
                             SyncClock *clock,
                             Backoff backoff,
                             QObject *parent)
    : QObject(parent)
    , m_core(core)
    , m_sleep(sleep)
    , m_wakeup(wakeup)
    , m_clock(clock ? clock : SyncClock::system())
    , m_backoff(std::move(backoff))
    , m_fetchTimer(m_clock->createTimer(this))
    , m_retryTimer(m_clock->createTimer(this))
    , m_tickTimer(m_clock->createTimer(this))
    , m_suspendTimer(m_clock->createTimer(this))
    , m_hideTimer(m_clock->createTimer(this))
    , m_runTimer(m_clock->createTimer(this))
{
    connect(m_runTimer, &SyncTimer::timeout, this, &SyncScheduler::onRunTimeout);
    connect(m_fetchTimer, &SyncTimer::timeout, this, &SyncScheduler::onFetchTimeout);
    connect(m_retryTimer, &SyncTimer::timeout, this, [this] {
        qCDebug(lcSync) << "retrying connection";
        reconcile();
    });
    connect(m_tickTimer, &SyncTimer::timeout, this, [this] {
        qCDebug(lcSync) << "own timer fired";
        wakeupFired();
    });
    connect(m_suspendTimer, &SyncTimer::timeout, this, [this] {
        qCDebug(lcSync) << "pending sends did not finish before sleep";
        finishSuspend();
    });
    connect(m_hideTimer, &SyncTimer::timeout, this, [this] {
        m_recentlyVisible = false;
        reconcile();
    });

    if (m_core) {
        connect(m_core, &CoreBackend::event, this, &SyncScheduler::handleCoreEvent);
    }
    if (m_wakeup) {
        connect(m_wakeup, &WakeupControl::wakeupFired, this, &SyncScheduler::wakeupFired);
        connect(m_wakeup, &WakeupControl::wakeupAvailableChanged, this, [this](bool available) {
            qCDebug(lcSync) << "scheduled wakeup available:" << available;
            if (m_started && m_nextSync.isValid() && !m_asleep) {
                planNext(true);
            }
        });
    }
}

SyncScheduler::~SyncScheduler() = default;

void SyncScheduler::setRunControl(RunControl *runs)
{
    if (m_runs) {
        m_runs->disconnect(this);
    }
    m_runs = runs;
    if (!runs) {
        return;
    }
    connect(runs, &RunControl::run, this, &SyncScheduler::onRun);
    connect(runs, &RunControl::changed, this, [this] {
        qCInfo(lcSync) << "background runs:" << (runManaged() ? "managed, interval" : "not managed") << m_runs->intervalMs();
        if (m_started && !m_asleep && !m_suspending) {
            planNext(true);
            reconcile();
        }
    });
}

void SyncScheduler::setTiming(const Timing &timing)
{
    m_timing = timing;
}

const SyncScheduler::Timing &SyncScheduler::timing() const
{
    return m_timing;
}

SyncScheduler::State SyncScheduler::state() const
{
    return m_state;
}

QDateTime SyncScheduler::nextSync() const
{
    return m_nextSync;
}

QDateTime SyncScheduler::lastSync() const
{
    return m_lastSync;
}

bool SyncScheduler::syncing() const
{
    return m_fetching || m_awaitingQueue;
}

QDateTime SyncScheduler::retryAt() const
{
    return m_retryAt;
}

void SyncScheduler::start()
{
    if (m_started) {
        return;
    }
    m_started = true;
    planNext();
    if (m_accountReady && !wantPersistent()) {
        // Background start in sparse mode: fetch once, then follow the interval.
        startFetch();
    } else {
        reconcile();
    }
}

// ---- inputs ----

void SyncScheduler::setWindowVisible(bool visible)
{
    if (visible == m_visible) {
        return;
    }
    m_visible = visible;
    if (visible) {
        m_hideTimer->stop();
        m_recentlyVisible = false;
        // Opening the window is a good moment to retry a failed connection.
        if (m_retryTimer->isActive()) {
            m_retryTimer->stop();
            m_backoff.reset();
        }
    } else if (m_timing.hideGraceMs > 0) {
        m_recentlyVisible = true;
        m_hideTimer->start(m_timing.hideGraceMs);
    }
    reconcile();
}

void SyncScheduler::setAccountReady(bool ready)
{
    if (ready == m_accountReady) {
        return;
    }
    m_accountReady = ready;
    if (!ready && m_fetching) {
        // Withdraws the wakeup and reconciles.
        endFetch(false);
        return;
    }
    // Wakeups only exist for a registered account: planned now, or withdrawn.
    planNext();
    if (ready && m_started && !wantPersistent()) {
        startFetch();
        return;
    }
    reconcile();
}

void SyncScheduler::setNetwork(Sync::Network network)
{
    if (network == m_network) {
        return;
    }
    const Sync::Network old = m_network;
    m_network = network;
    qCDebug(lcSync) << "network" << old << "->" << network;

    const bool wentOffline = network == Sync::Network::Offline;
    const bool cameBack = old == Sync::Network::Offline;
    bool fetchNow = false;

    if (wentOffline) {
        m_retryTimer->stop();
        if (m_fetching && !m_waitingForNetwork) {
            // Give the network a short chance to come back (NetworkManager often drops it around resume).
            m_waitingForNetwork = true;
            const qint64 remaining = m_fetchEndMs - m_clock->monotonicMs();
            m_fetchTimer->start(std::clamp<qint64>(remaining, 0, m_timing.networkGraceMs));
        }
    } else if (cameBack) {
        m_backoff.reset();
        m_retryTimer->stop();
        if (m_fetching && m_waitingForNetwork) {
            m_waitingForNetwork = false;
            if (m_fetchEndMs == 0) {
                m_fetchEndMs = m_clock->monotonicMs() + m_timing.fetchDeadlineMs;
            }
            const qint64 remaining = m_fetchEndMs - m_clock->monotonicMs();
            if (remaining <= 0) {
                endFetch(false);
                return;
            }
            m_fetchTimer->start(remaining);
        } else if (m_started && !m_fetching && !m_asleep && !m_suspending && !wantPersistent()) {
            fetchNow = true;
        }
    }

    if (m_started && wentOffline != cameBack && !m_fetching && !m_asleep && !m_suspending) {
        // The offline stretch changes the interval.
        planNext(true);
    }
    if (fetchNow) {
        startFetch();
    } else {
        reconcile();
    }
}

void SyncScheduler::networkChanged()
{
    if (m_retryTimer->isActive()) {
        qCDebug(lcSync) << "network changed, retrying now";
        m_retryTimer->stop();
        m_backoff.reset();
        reconcile();
    }
}

void SyncScheduler::mediumChanged()
{
    if (m_retryTimer->isActive()) {
        networkChanged();
        return;
    }
    if (m_commanded == Link::Persistent && coreOnline()) {
        qCInfo(lcSync) << "network medium changed, connecting anew";
        sendDisconnect();
        sendConnect(Link::Persistent);
    }
}

void SyncScheduler::fetchNow()
{
    if (!m_started) {
        return;
    }
    qCInfo(lcSync) << "fetch requested";
    if (m_asleep) {
        resumed();
        return;
    }
    startFetch();
}

void SyncScheduler::prepareForSleep()
{
    if (m_suspending || m_asleep) {
        return;
    }
    qCDebug(lcSync) << "preparing for sleep";
    m_suspending = true;
    if (m_fetching) {
        m_fetching = false;
        m_waitingForNetwork = false;
        m_fetchTimer->stop();
        m_fetchEndMs = 0;
        m_blocker.reset();
        Q_EMIT fetchFinished(false);
    }
    m_retryTimer->stop();
    // A run that is still open ends with the sleep.
    finishRun();
    if (m_started) {
        ensureWakeupPlanned();
    }

    const bool linked = m_commanded != Link::None || m_coreState != "offline"_L1;
    m_kept = linked && keepLink() && m_commanded == Link::Persistent && coreOnline();
    if (m_kept) {
        // The connection stays: runs keep it alive, data on it wakes the system. The core finishes what it is
        // doing before we may be frozen.
        qCInfo(lcSync) << "keeping the connection through sleep";
        sendKeepalive(false);
        m_suspendTimer->start(m_timing.suspendGraceMs);
        updateState();
    } else if (linked) {
        // The core flushes pending sends before it reports offline.
        sendDisconnect();
        m_commanded = Link::None;
        m_suspendTimer->start(m_timing.suspendGraceMs);
        updateState();
    } else {
        finishSuspend();
    }
}

void SyncScheduler::resumed()
{
    const qint64 now = m_clock->monotonicMs();
    const bool wasSleeping = m_asleep || m_suspending;
    if (!wasSleeping && m_lastResumeMs >= 0 && now - m_lastResumeMs < m_timing.resumeDedupMs) {
        return;
    }
    qCDebug(lcSync) << "resumed" << (wasSleeping ? "after announced sleep" : "after unannounced sleep");
    m_lastResumeMs = now;
    m_suspendTimer->stop();
    m_suspending = false;
    m_asleep = false;
    const bool kept = m_kept;
    m_kept = false;
    if (!m_started) {
        updateState();
        return;
    }
    m_backoff.reset();
    m_retryTimer->stop();
    if (kept && m_commanded == Link::Persistent) {
        // The connection was left open: see whether it still answers instead of fetching anew.
        checkLink();
        updateState();
        return;
    }
    if (!wasSleeping && m_commanded != Link::None) {
        // Sleep was not announced, so the old connection is most likely dead.
        sendDisconnect();
        m_commanded = Link::None;
    }
    if (m_fetching) {
        reconcile();
        return;
    }
    startFetch();
}

void SyncScheduler::wakeupFired()
{
    if (!m_started || m_suspending) {
        return;
    }
    if (m_asleep) {
        // The callback can arrive before PrepareForSleep(false).
        resumed();
        return;
    }
    if (m_fetching) {
        return;
    }
    startFetch();
}

void SyncScheduler::handleCoreEvent(const QString &type, const QJsonObject &payload)
{
    if (type == "connection"_L1) {
        onConnection(payload);
    } else if (type == "result"_L1) {
        if (m_keepaliveId && payload.value("id"_L1).toInteger() == m_keepaliveId) {
            onKeepaliveResult(payload.value("ok"_L1).toBool());
        }
    } else if (type == "queue_empty"_L1) {
        qCDebug(lcSync) << "queue empty";
        setAwaitingQueue(false);
        if (m_fetching) {
            endFetch(true);
        } else if (m_commanded == Link::Persistent) {
            m_backoff.reset();
            markSynced();
            planNext();
            if (m_run) {
                // Opened anew in a run: let the core finish before the run is answered.
                sendKeepalive(false);
            }
        }
    } else if (type == "account_state"_L1) {
        setAccountReady(payload.value("state"_L1).toString() == "registered"_L1);
    } else if (type == "scheduled"_L1) {
        const qint64 next = payload.value("next"_L1).toInteger();
        setDeadline(next > 0 ? QDateTime::fromMSecsSinceEpoch(next) : QDateTime());
    }
}

void SyncScheduler::setDeadline(const QDateTime &at)
{
    if (at == m_deadline) {
        return;
    }
    m_deadline = at;
    qCDebug(lcSync) << "next scheduled message" << at;
    if (m_started && !m_asleep && !m_suspending) {
        planNext(true);
    }
}

void SyncScheduler::setMode(Sync::Mode mode)
{
    if (mode == m_mode) {
        return;
    }
    qCInfo(lcSync) << "mode" << mode;
    m_mode = mode;
    reconcile();
}

void SyncScheduler::setWakeIntervalMinutes(int minutes)
{
    minutes = std::max(0, minutes);
    if (minutes == m_intervalMin) {
        return;
    }
    m_intervalMin = minutes;
    if (m_started && !m_fetching && !m_asleep) {
        planNext(true);
    }
}

void SyncScheduler::setPower(Sync::Power power)
{
    if (power == m_power) {
        return;
    }
    qCDebug(lcSync) << "power" << power;
    m_power = power;
    if (m_started && !m_fetching && !m_asleep) {
        planNext(true);
    }
    reconcile();
}

void SyncScheduler::setNightStretch(bool enabled)
{
    if (enabled == m_nightStretch) {
        return;
    }
    m_nightStretch = enabled;
    if (m_started && !m_fetching && !m_asleep) {
        planNext(true);
    }
}

void SyncScheduler::setNightHours(int startHour, int endHour)
{
    startHour = std::clamp(startHour, 0, 23);
    endHour = std::clamp(endHour, 0, 23);
    if (startHour == m_nightStart && endHour == m_nightEnd) {
        return;
    }
    m_nightStart = startHour;
    m_nightEnd = endHour;
    if (m_started && !m_fetching && !m_asleep) {
        planNext(true);
    }
}

void SyncScheduler::setLowBatteryStretch(bool enabled)
{
    if (enabled == m_lowBatteryStretch) {
        return;
    }
    m_lowBatteryStretch = enabled;
    if (m_started && !m_fetching && !m_asleep) {
        planNext(true);
    }
    reconcile();
}

// ---- policy ----

bool SyncScheduler::networkUsable() const
{
    return m_network != Sync::Network::Offline;
}

bool SyncScheduler::wantPersistent() const
{
    if (m_visible || m_recentlyVisible) {
        return true;
    }
    if (m_mode != Sync::Mode::Persistent) {
        return false;
    }
    const bool lowPower = m_power == Sync::Power::Low || m_power == Sync::Power::Critical;
    return !(m_lowBatteryStretch && lowPower);
}

bool SyncScheduler::coreOnline() const
{
    return m_coreState == "online"_L1 || m_coreState == "draining"_L1;
}

SyncScheduler::Link SyncScheduler::desiredLink() const
{
    if (!m_started || !m_accountReady || !networkUsable()) {
        return Link::None;
    }
    if (m_asleep || m_suspending) {
        return m_kept ? Link::Persistent : Link::None;
    }
    if (wantPersistent()) {
        return Link::Persistent;
    }
    return m_fetching ? Link::Drain : Link::None;
}

bool SyncScheduler::isNight() const
{
    if (m_nightStart == m_nightEnd) {
        return false;
    }
    const int h = m_clock->now().time().hour();
    return m_nightStart < m_nightEnd ? (h >= m_nightStart && h < m_nightEnd) : (h >= m_nightStart || h < m_nightEnd);
}

qint64 SyncScheduler::effectiveIntervalMs() const
{
    if (m_intervalMin <= 0) {
        return 0;
    }
    const qint64 base = qint64(m_intervalMin) * 60'000;
    qint64 factor = 1;
    if (m_nightStretch && isNight()) {
        factor *= m_timing.nightFactor;
    }
    if (m_lowBatteryStretch) {
        if (m_power == Sync::Power::Low) {
            factor *= m_timing.lowBatteryFactor;
        } else if (m_power == Sync::Power::Critical) {
            factor *= m_timing.criticalBatteryFactor;
        }
    }
    if (m_network == Sync::Network::Offline) {
        factor *= m_timing.offlineFactor;
    }
    return std::min(base * factor, std::max(base, m_timing.maxIntervalMs));
}

void SyncScheduler::reconcile()
{
    const Link want = desiredLink();
    if (want == Link::None) {
        m_retryTimer->stop();
    }
    if (want != Link::None && m_retryTimer->isActive()) {
        updateState();
        return;
    }
    if (want != m_commanded) {
        if (want == Link::None) {
            sendDisconnect();
        } else {
            sendConnect(want);
        }
        m_commanded = want;
    }
    updateState();
}

void SyncScheduler::updateState()
{
    State s;
    if (m_asleep) {
        s = State::Asleep;
    } else if (m_suspending) {
        s = State::Suspending;
    } else if (m_fetching) {
        s = State::Fetching;
    } else if (!networkUsable()) {
        s = State::Offline;
    } else if (m_retryTimer->isActive()) {
        s = State::Backoff;
    } else if (m_commanded == Link::Persistent) {
        s = State::Connected;
    } else {
        s = State::Idle;
    }
    if (!m_retryTimer->isActive()) {
        m_retryAt = {};
    }
    const bool stateChanged = s != m_state;
    if (stateChanged) {
        qCInfo(lcSync) << "state" << m_state << "->" << s;
        m_state = s;
    }
    const bool statusDiffers = syncing() != m_publishedSyncing || m_retryAt != m_publishedRetryAt;
    m_publishedSyncing = syncing();
    m_publishedRetryAt = m_retryAt;
    if (stateChanged) {
        Q_EMIT this->stateChanged(s);
    }
    if (statusDiffers) {
        Q_EMIT statusChanged();
    }
}

void SyncScheduler::setAwaitingQueue(bool awaiting)
{
    if (awaiting != m_awaitingQueue) {
        m_awaitingQueue = awaiting;
        updateState();
    }
}

void SyncScheduler::sendConnect(Link link)
{
    if (!m_core) {
        return;
    }
    qCDebug(lcSync) << "connect" << (link == Link::Persistent ? "persistent" : "drain");
    m_core->command(QJsonObject{
        {u"cmd"_s, u"connect"_s},
        {u"mode"_s, link == Link::Persistent ? u"persistent"_s : u"drain"_s},
    });
}

void SyncScheduler::sendDisconnect()
{
    if (!m_core) {
        return;
    }
    qCDebug(lcSync) << "disconnect";
    ++m_expectedOffline;
    m_core->command(QJsonObject{{u"cmd"_s, u"disconnect"_s}});
}

void SyncScheduler::onConnection(const QJsonObject &payload)
{
    m_coreState = payload.value("state"_L1).toString();
    if (m_coreState == "connecting"_L1) {
        setAwaitingQueue(true);
        return;
    }
    if (m_coreState != "offline"_L1) {
        updateState();
        return;
    }
    // The core answers every disconnect with one offline, in the order of the commands and never with an error.
    const bool expected = !payload.contains("error"_L1) && m_expectedOffline > 0;
    if (expected) {
        --m_expectedOffline;
    }
    setAwaitingQueue(false);
    if (m_suspending) {
        finishSuspend();
        return;
    }
    if (m_commanded == Link::None || expected) {
        // Our own disconnect; a connection asked for meanwhile announces itself with "connecting".
        updateState();
        return;
    }
    // Lost or failed while a connection was wanted.
    qCDebug(lcSync) << "connection lost:" << payload.value("error"_L1).toString();
    m_commanded = Link::None;
    if (desiredLink() != Link::None) {
        scheduleRetry();
    }
    reconcile();
}

void SyncScheduler::scheduleRetry()
{
    const qint64 delay = m_backoff.next();
    qCInfo(lcSync) << "retry in" << delay << "ms";
    m_retryTimer->start(delay);
    m_retryAt = m_clock->now().addMSecs(delay);
    updateState();
}

// ---- fetch ----

void SyncScheduler::startFetch()
{
    if (!m_started || m_fetching || m_asleep || m_suspending) {
        return;
    }
    if (!m_accountReady) {
        planNext();
        return;
    }
    if (m_commanded == Link::Persistent && coreOnline()) {
        // A live connection delivers on its own; nothing to fetch.
        markSynced();
        planNext();
        updateState();
        return;
    }
    qCInfo(lcSync) << "fetch starts";
    m_fetching = true;
    if (m_sleep) {
        m_blocker = m_sleep->blockSleep(u"Fetching messages"_s);
    }
    m_retryTimer->stop();
    m_backoff.reset();
    if (networkUsable()) {
        m_waitingForNetwork = false;
        m_fetchEndMs = m_clock->monotonicMs() + m_timing.fetchDeadlineMs;
        m_fetchTimer->start(m_timing.fetchDeadlineMs);
    } else {
        m_waitingForNetwork = true;
        m_fetchEndMs = 0;
        m_fetchTimer->start(m_timing.networkGraceMs);
    }
    reconcile();
}

void SyncScheduler::onFetchTimeout()
{
    if (m_fetching) {
        qCDebug(lcSync) << (m_waitingForNetwork ? "no network for fetch" : "fetch deadline reached");
        endFetch(false);
    }
}

void SyncScheduler::endFetch(bool complete)
{
    m_fetching = false;
    m_waitingForNetwork = false;
    m_fetchTimer->stop();
    m_fetchEndMs = 0;
    if (complete) {
        markSynced();
        m_backoff.reset();
        if (m_commanded == Link::Drain) {
            // The core closes a drain connection by itself after queue_empty.
            m_commanded = Link::None;
        }
    }
    // Plan the next wakeup before the system may sleep again.
    planNext();
    m_blocker.reset();
    reconcile();
    qCInfo(lcSync) << "fetch finished, complete:" << complete;
    Q_EMIT fetchFinished(complete);
    finishRun();
}

void SyncScheduler::markSynced()
{
    m_lastSync = m_clock->now();
    Q_EMIT lastSyncChanged(m_lastSync);
}

void SyncScheduler::planNext(bool keepBase)
{
    if (!m_started) {
        return;
    }
    updateRunRequest();
    if (runManaged()) {
        // The service runs us; wakeups of our own would only add to its.
        if (m_ownWakeup) {
            m_ownWakeup = false;
            if (m_wakeup) {
                m_wakeup->clearWakeup();
            }
            m_tickTimer->stop();
        }
        m_plannedAt = {};
        const QDateTime deadline = m_accountReady ? m_deadline : QDateTime();
        m_runs->setTime(deadline);
        const qint64 interval = m_accountReady ? m_runs->intervalMs() : 0;
        QDateTime next = interval > 0 ? m_clock->now().addMSecs(interval) : QDateTime();
        if (deadline.isValid() && (!next.isValid() || deadline < next)) {
            next = deadline;
        }
        if (next != m_nextSync) {
            m_nextSync = next;
            Q_EMIT nextSyncChanged(m_nextSync);
        }
        return;
    }
    // Without a registered account (not set up, or the core did not start) there is nothing to fetch; neither
    // scheduled wakeups nor the own timer, which would wake the phone for nothing.
    const qint64 interval = m_accountReady ? effectiveIntervalMs() : 0;
    const QDateTime now = m_clock->now();
    // A scheduled message is due before the next regular fetch: wake for it (the core sends it on connect).
    const QDateTime deadline = m_accountReady ? m_deadline : QDateTime();
    if (interval <= 0 && !deadline.isValid()) {
        if (!m_nextSync.isValid() && !m_tickTimer->isActive()) {
            return;
        }
        m_plannedAt = {};
        m_nextSync = {};
        if (m_wakeup) {
            m_wakeup->clearWakeup();
        }
        m_tickTimer->stop();
        m_ownWakeup = false;
        Q_EMIT nextSyncChanged(m_nextSync);
        return;
    }
    if (!keepBase || !m_plannedAt.isValid()) {
        m_plannedAt = now;
    }
    QDateTime next = interval > 0 ? m_plannedAt.addMSecs(interval) : QDateTime();
    if (deadline.isValid() && (!next.isValid() || deadline < next)) {
        next = deadline;
    }
    if (now.msecsTo(next) < MinLeadMs) {
        next = now.addMSecs(MinLeadMs);
    }
    m_nextSync = next;

    const qint64 ms = now.msecsTo(m_nextSync);
    const bool rtc = m_wakeup && m_wakeup->isWakeupAvailable();
    if (rtc) {
        m_wakeup->scheduleWakeup(m_nextSync);
    }
    // Own timer: the only source without scheduled wakeups, a safety net otherwise.
    m_tickTimer->start(ms + (rtc ? m_timing.fallbackSlackMs : 0));
    m_ownWakeup = true;
    qCDebug(lcSync) << "next sync" << m_nextSync << (rtc ? "(scheduled wakeup)" : "(own timer only)");
    Q_EMIT nextSyncChanged(m_nextSync);
}

void SyncScheduler::ensureWakeupPlanned()
{
    if (!m_nextSync.isValid() || m_clock->now().msecsTo(m_nextSync) < PlannedWakeupMarginMs) {
        planNext();
    }
}

void SyncScheduler::finishSuspend()
{
    m_suspendTimer->stop();
    if (!m_suspending) {
        return;
    }
    m_suspending = false;
    m_asleep = true;
    updateState();
    if (m_sleep) {
        m_sleep->releaseSleepDelay();
    }
}

// ---- background runs ----

bool SyncScheduler::runManaged() const
{
    return m_runs && m_runs->managed();
}

bool SyncScheduler::keepLink() const
{
    if (!runManaged() || !wantPersistent()) {
        return false;
    }
    const qint64 interval = m_runs->intervalMs();
    return interval > 0 && interval <= m_timing.keepLimitMs;
}

void SyncScheduler::updateRunRequest()
{
    if (!m_runs) {
        return;
    }
    qint64 want = 0;
    if (m_accountReady) {
        const bool lowPower = m_power == Sync::Power::Low || m_power == Sync::Power::Critical;
        const bool persistent = m_mode == Sync::Mode::Persistent && !(m_lowBatteryStretch && lowPower);
        // Often enough to keep the connection open if the service grants it, else the fetch interval.
        want = persistent ? m_timing.keepaliveMs : effectiveIntervalMs();
    }
    m_runs->request(want, want > 0);
}

void SyncScheduler::onRun(const SyncRun &run)
{
    if (m_run) {
        m_runs->done(m_run);
    }
    m_run = run.id;
    m_runExtended = false;
    if (!m_started || !m_accountReady) {
        finishRun();
        return;
    }
    if (run.budgetMs > 0) {
        m_runTimer->start(std::max<qint64>(run.budgetMs - m_timing.runMarginMs, 100));
    }
    if (run.reason == SyncRun::Reason::NetworkChange) {
        // Comes after the announcement of the sleep. A connection we closed for it needs nothing; a kept one runs
        // over the network that goes away.
        if (m_kept && m_commanded == Link::Persistent && !m_suspending) {
            qCInfo(lcSync) << "network changes for the sleep, connecting anew";
            sendDisconnect();
            sendConnect(Link::Persistent);
        } else {
            finishRun();
        }
        return;
    }
    if (m_suspending) {
        finishRun();
        return;
    }
    if (m_asleep) {
        // The run can arrive before the notice of the resume.
        resumed();
    } else if (m_commanded == Link::Persistent) {
        checkLink();
    } else {
        startFetch();
    }
    if (!m_keepaliveId && !m_fetching && !m_awaitingQueue) {
        finishRun();
    }
}

void SyncScheduler::onRunTimeout()
{
    if (!m_run) {
        return;
    }
    if (!m_runExtended) {
        m_runExtended = true;
        const qint64 granted = m_runs ? m_runs->extend(m_run, m_timing.runExtendMs) : 0;
        if (granted > 0) {
            qCDebug(lcSync) << "run extended by" << granted << "ms";
            m_runTimer->start(granted);
            return;
        }
    }
    qCInfo(lcSync) << "time of the run is over";
    if (m_fetching) {
        endFetch(false);
    } else {
        finishRun();
    }
}

void SyncScheduler::finishRun()
{
    if (!m_run) {
        return;
    }
    m_runTimer->stop();
    const quint64 run = std::exchange(m_run, 0);
    if (m_runs) {
        m_runs->done(run);
    }
}

void SyncScheduler::checkLink()
{
    if (!m_keepaliveId && coreOnline()) {
        sendKeepalive(true);
    }
}

// The core asks the server for a keepalive (ping) and answers when everything that came before the server's answer
// is processed and pending sends are out.
void SyncScheduler::sendKeepalive(bool ping)
{
    if (!m_core || m_keepaliveId) {
        return;
    }
    m_keepaliveId = m_core->command(QJsonObject{{u"cmd"_s, u"keepalive"_s}, {u"ping"_s, ping}});
}

void SyncScheduler::onKeepaliveResult(bool ok)
{
    m_keepaliveId = 0;
    if (m_suspending) {
        if (ok) {
            finishSuspend();
        } else {
            // Not in a state to be kept: close it as without a run service; its "offline" ends the suspend.
            m_kept = false;
            sendDisconnect();
            m_commanded = Link::None;
        }
        return;
    }
    if (ok) {
        m_backoff.reset();
        markSynced();
        finishRun();
        return;
    }
    if (m_commanded == Link::Persistent && desiredLink() == Link::Persistent) {
        qCInfo(lcSync) << "connection does not answer, connecting anew";
        sendDisconnect();
        sendConnect(Link::Persistent);
        return;
    }
    finishRun();
}

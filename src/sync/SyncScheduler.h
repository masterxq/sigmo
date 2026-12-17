// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "Backoff.h"
#include "SyncPorts.h"

#include <QDateTime>
#include <QJsonObject>
#include <QObject>
#include <QPointer>

#include <memory>

class CoreBackend;
class SyncClock;
class SyncTimer;

// Decides when the core keeps a connection, fetches the queue or stays offline. The policy is the table in
// docs/architektur.md ("Verbindung und Strom"):
//
//   window visible, network            persistent connection
//   background, awake, network         persistent connection (mode Persistent) or fetch at the interval (Sparse)
//   no network                         disconnected, no retries; waits for a network change
//   before sleep                       disconnect, give pending sends up to 2 s, then release the delay inhibitor
//   after wakeup from sleep            connect right away and fetch until queue_empty
//   scheduled wakeup                   block inhibitor, fetch until queue_empty (at most 45 s), release, plan next
//   scheduled message due              wakeup and fetch at its time (the core sends it on connect)
//   connection failure                 backoff 5 s .. 15 min with random share; immediate retry on network change
//   no platform signals                own monotonic timer at the interval; resume detection from outside
//
// With a service that hands out background runs (RunControl, lull) the rows around sleep change:
//
//   runs at most ~80 s apart           the persistent connection stays open through sleep; every run asks the
//                                      server for a keepalive (the server drops a connection idle for ~85 s) and
//                                      ends when the answer and everything before it is processed; a connection
//                                      that does not answer is opened anew. Incoming data wakes the system and
//                                      gives a run.
//   runs further apart                 disconnect before sleep as above; every run fetches until queue_empty
//   run "network change"               a kept connection is opened anew over the network that is left
//   scheduled wakeups, own timer       not used; the service runs us, also for a scheduled message
//
// Every input is optional: without SleepControl no inhibitors are taken, without WakeupControl only the own timer
// runs, without network information connecting is simply attempted (failures back off).
class SyncScheduler : public QObject
{
    Q_OBJECT
    Q_PROPERTY(State state READ state NOTIFY stateChanged)
    Q_PROPERTY(QDateTime nextSync READ nextSync NOTIFY nextSyncChanged)
    Q_PROPERTY(QDateTime lastSync READ lastSync NOTIFY lastSyncChanged)
    Q_PROPERTY(bool syncing READ syncing NOTIFY statusChanged)
    Q_PROPERTY(QDateTime retryAt READ retryAt NOTIFY statusChanged)

public:
    enum class State {
        Offline, // no network
        Connected, // persistent connection wanted (connecting or online)
        Idle, // background in sparse mode, between fetches
        Fetching, // fetching the queue (wakeup, resume, network back, startup)
        Backoff, // waiting to retry after a failed connection
        Suspending, // system is about to sleep, connection is being closed
        Asleep, // delay inhibitor released, waiting for resume
    };
    Q_ENUM(State)

    struct Timing {
        qint64 fetchDeadlineMs = 45'000; // upper bound for a fetch until queue_empty
        qint64 networkGraceMs = 10'000; // how long a fetch waits for the network after a wakeup
        qint64 suspendGraceMs = 2'000; // how long pending sends may delay sleep
        qint64 hideGraceMs = 60'000; // persistent connection kept after the window was hidden (Sparse mode)
        qint64 resumeDedupMs = 5'000; // resume notifications closer than this are one resume
        qint64 fallbackSlackMs = 60'000; // own timer fires this much after a scheduled wakeup that did not arrive
        qint64 maxIntervalMs = 4 * 3600'000; // cap for the stretched wakeup interval
        qint64 keepaliveMs = 85'000; // interval asked of a run service to keep the connection open through sleep
        qint64 keepLimitMs = 80'000; // granted intervals up to this keep it open
        qint64 runMarginMs = 300; // a run is answered this long before its time is over
        qint64 runExtendMs = 10'000; // more time asked for once when a run needs to connect anew
        int nightFactor = 4;
        int lowBatteryFactor = 2;
        int criticalBatteryFactor = 4;
        int offlineFactor = 4;
    };

    // core, sleep, wakeup and clock may be null (clock defaults to SyncClock::system()). None is owned.
    SyncScheduler(CoreBackend *core,
                  SleepControl *sleep,
                  WakeupControl *wakeup,
                  SyncClock *clock = nullptr,
                  Backoff backoff = Backoff(),
                  QObject *parent = nullptr);
    ~SyncScheduler() override;

    // Background runs from a service (may be null, not owned). Set before start().
    void setRunControl(RunControl *runs);

    void setTiming(const Timing &timing);
    const Timing &timing() const;

    State state() const;
    QDateTime nextSync() const;
    QDateTime lastSync() const;
    // Messages are being fetched: a fetch runs, or a connection is up but has not delivered its queue yet.
    bool syncing() const;
    // Next connection attempt after a failure (invalid when none is planned).
    QDateTime retryAt() const;
    // Effective wakeup interval in ms after night, battery and offline stretching (0 = no wakeups).
    qint64 effectiveIntervalMs() const;

    // Begins scheduling. Inputs set before are taken into account.
    void start();

public Q_SLOTS:
    // Main window shown on screen (true) or hidden/closed (false).
    void setWindowVisible(bool visible);
    // Only a registered account connects. Also derived from the core event account_state.
    void setAccountReady(bool ready);

    void setNetwork(Sync::Network network);
    // Route, medium or address changed without a change of reachability: retry a failed connection right away.
    void networkChanged();
    // The medium changed (WLAN <-> mobile): a live connection is bound to the old route and is built anew.
    void mediumChanged();

    // logind PrepareForSleep(true).
    void prepareForSleep();
    // logind PrepareForSleep(false), or a detected clock jump.
    void resumed();
    // Scheduled wakeup arrived (PowerDevil callback).
    void wakeupFired();
    // The user asked for messages now: fetch (or note the live connection as current).
    void fetchNow();

    // Connected to CoreBackend::event by the constructor when a core is given.
    void handleCoreEvent(const QString &type, const QJsonObject &payload);

    // Time of the earliest scheduled message (invalid: none); a wakeup and fetch is planned for it. Also taken
    // from the core event "scheduled".
    void setDeadline(const QDateTime &at);
    void setMode(Sync::Mode mode);
    // 0 disables scheduled wakeups.
    void setWakeIntervalMinutes(int minutes);
    void setPower(Sync::Power power);
    void setNightStretch(bool enabled);
    // Night is [startHour, endHour) in local time, may wrap midnight.
    void setNightHours(int startHour, int endHour);
    void setLowBatteryStretch(bool enabled);

Q_SIGNALS:
    void stateChanged(SyncScheduler::State state);
    // syncing() or retryAt() changed.
    void statusChanged();
    void nextSyncChanged(const QDateTime &next);
    void lastSyncChanged(const QDateTime &last);
    // A fetch ended; complete is false when the deadline or the network grace ran out.
    void fetchFinished(bool complete);

private:
    enum class Link { None, Persistent, Drain };

    bool networkUsable() const;
    bool wantPersistent() const;
    bool coreOnline() const;
    Link desiredLink() const;
    bool isNight() const;

    void reconcile();
    void updateState();
    void sendConnect(Link link);
    void sendDisconnect();

    void startFetch();
    void endFetch(bool complete);
    void markSynced();
    // keepBase: keep the time of the last plan and only apply a changed interval.
    void planNext(bool keepBase = false);
    void ensureWakeupPlanned();
    void scheduleRetry();
    void finishSuspend();
    void onFetchTimeout();
    void onConnection(const QJsonObject &payload);
    void setAwaitingQueue(bool awaiting);

    bool runManaged() const;
    bool keepLink() const;
    void updateRunRequest();
    void onRun(const SyncRun &run);
    void onRunTimeout();
    void finishRun();
    void checkLink();
    void sendKeepalive(bool ping);
    void onKeepaliveResult(bool ok);

    QPointer<CoreBackend> m_core;
    SleepControl *m_sleep;
    QPointer<WakeupControl> m_wakeup;
    SyncClock *m_clock;
    Backoff m_backoff;
    Timing m_timing;

    SyncTimer *m_fetchTimer;
    SyncTimer *m_retryTimer;
    SyncTimer *m_tickTimer;
    SyncTimer *m_suspendTimer;
    SyncTimer *m_hideTimer;
    SyncTimer *m_runTimer;

    QPointer<RunControl> m_runs;
    // Run in progress (0 = none) and whether more time was asked for it already.
    quint64 m_run = 0;
    bool m_runExtended = false;
    // The persistent connection was left open for the sleep.
    bool m_kept = false;
    // Command id of the keepalive in flight, 0 = none.
    qint64 m_keepaliveId = 0;
    // A wakeup of our own (scheduled wakeup, own timer) is planned.
    bool m_ownWakeup = false;

    bool m_started = false;
    bool m_visible = false;
    bool m_recentlyVisible = false;
    bool m_accountReady = false;
    Sync::Network m_network = Sync::Network::Unknown;
    Sync::Mode m_mode = Sync::Mode::Persistent;
    Sync::Power m_power = Sync::Power::Unknown;
    int m_intervalMin = 15;
    bool m_nightStretch = true;
    int m_nightStart = 23;
    int m_nightEnd = 7;
    bool m_lowBatteryStretch = true;

    bool m_asleep = false;
    bool m_suspending = false;
    bool m_fetching = false;
    bool m_waitingForNetwork = false;
    qint64 m_fetchEndMs = 0;
    std::unique_ptr<SleepBlocker> m_blocker;
    Link m_commanded = Link::None;
    QString m_coreState = QStringLiteral("offline");
    qint64 m_lastResumeMs = -1;
    // Disconnects sent whose "offline" has not arrived yet; such an "offline" is no loss of a newer connection.
    int m_expectedOffline = 0;
    bool m_awaitingQueue = false;
    QDateTime m_retryAt;
    bool m_publishedSyncing = false;
    QDateTime m_publishedRetryAt;

    QDateTime m_deadline;
    QDateTime m_plannedAt;
    QDateTime m_nextSync;
    QDateTime m_lastSync;
    State m_state = State::Idle;
};

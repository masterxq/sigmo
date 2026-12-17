// SPDX-License-Identifier: AGPL-3.0-or-later
#include "Fakes.h"
#include "sync/SyncScheduler.h"

#include <QSignalSpy>
#include <QTest>

using namespace Qt::StringLiterals;
using State = SyncScheduler::State;

namespace
{
constexpr qint64 Minute = 60'000;
}

class TestSyncScheduler : public QObject
{
    Q_OBJECT

    QStringList log;
    std::unique_ptr<VirtualClock> clock;
    std::unique_ptr<FakeCore> core;
    std::unique_ptr<FakeSleep> sleep;
    std::unique_ptr<FakeWakeup> wakeup;
    std::unique_ptr<FakeRuns> runs;
    std::unique_ptr<SyncScheduler> sched;

    // Random share fixed at 0.5: backoff delays are exactly nominal.
    void make(bool withWakeup = true, bool withSleep = true)
    {
        log.clear();
        clock = std::make_unique<VirtualClock>();
        core = std::make_unique<FakeCore>(&log);
        sleep = std::make_unique<FakeSleep>(&log);
        wakeup = std::make_unique<FakeWakeup>(clock.get(), &log);
        sched = std::make_unique<SyncScheduler>(core.get(),
                                                withSleep ? sleep.get() : nullptr,
                                                withWakeup ? wakeup.get() : nullptr,
                                                clock.get(),
                                                Backoff(Backoff::Params{}, [] {
                                                    return 0.5;
                                                }));
    }

    // A scheduler with a run service that grants the interval; persistent mode, settled online.
    void settleManaged(qint64 grantedMs)
    {
        make();
        runs = std::make_unique<FakeRuns>(&log);
        runs->granted = grantedMs;
        sched->setRunControl(runs.get());
        settlePersistent();
    }

    // Started, registered, network online, given mode, window hidden; log cleared afterwards.
    void startBackground(Sync::Mode mode)
    {
        sched->setMode(mode);
        sched->setNetwork(Sync::Network::Online);
        sched->setAccountReady(true);
        sched->start();
    }

    // Brings a sparse-mode scheduler through its startup fetch to Idle.
    void settleSparse()
    {
        startBackground(Sync::Mode::Sparse);
        QCOMPARE(sched->state(), State::Fetching);
        core->connection(u"online"_s);
        core->emitEvent(u"queue_empty"_s);
        core->connection(u"offline"_s);
        QCOMPARE(sched->state(), State::Idle);
        log.clear();
    }

    void settlePersistent()
    {
        startBackground(Sync::Mode::Persistent);
        core->connection(u"online"_s);
        core->emitEvent(u"queue_empty"_s);
        QCOMPARE(sched->state(), State::Connected);
        log.clear();
    }

    void goToSleep()
    {
        sched->prepareForSleep();
        if (sched->state() == State::Suspending) {
            core->connection(u"offline"_s);
        }
        QCOMPARE(sched->state(), State::Asleep);
        log.clear();
    }

    // Sleep with the connection kept (a run service with a short interval).
    void goToSleepKept()
    {
        sched->prepareForSleep();
        core->result(true);
        QCOMPARE(sched->state(), State::Asleep);
        log.clear();
    }

private Q_SLOTS:
    void init()
    {
        make();
    }

    // ---- table rows ----

    void windowVisibleConnectsPersistently()
    {
        sched->setMode(Sync::Mode::Sparse);
        sched->setNetwork(Sync::Network::Online);
        sched->setAccountReady(true);
        sched->setWindowVisible(true);
        sched->start();
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"connect:persistent"_s});
        QCOMPARE(sched->state(), State::Connected);
        QCOMPARE(sleep->activeBlockers, 0);
    }

    void backgroundPersistentByDefault()
    {
        sched->setNetwork(Sync::Network::Online);
        sched->setAccountReady(true);
        sched->start();
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"connect:persistent"_s});
        QCOMPARE(sched->state(), State::Connected);
    }

    void backgroundSparseFetchesThenIdles()
    {
        startBackground(Sync::Mode::Sparse);
        QCOMPARE(sched->state(), State::Fetching);
        QCOMPARE(sleep->activeBlockers, 1);
        QVERIFY(log.contains(u"connect:drain"_s));
        log.clear();

        QSignalSpy finished(sched.get(), &SyncScheduler::fetchFinished);
        core->emitEvent(u"queue_empty"_s);
        QCOMPARE(finished.size(), 1);
        QCOMPARE(finished.at(0).at(0).toBool(), true);
        // The core closes a drain connection itself: no disconnect from us.
        QCOMPARE(log, (QStringList{u"wake+15"_s, u"unblock"_s}));
        QCOMPARE(sched->state(), State::Idle);
        QVERIFY(sched->lastSync().isValid());

        core->connection(u"offline"_s);
        QCOMPARE(sched->state(), State::Idle);
        clock->advance(10 * Minute);
        QVERIFY(log.filter(u"connect"_s).isEmpty());
    }

    void unknownNetworkStillConnects()
    {
        sched->setAccountReady(true);
        sched->start();
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"connect:persistent"_s});
    }

    void noNetworkDisconnectsWithoutRetries()
    {
        settlePersistent();
        sched->setNetwork(Sync::Network::Offline);
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"disconnect"_s});
        QCOMPARE(sched->state(), State::Offline);
        core->connection(u"offline"_s);
        log.clear();
        clock->advance(3 * 3600'000);
        QVERIFY(log.filter(u"connect"_s).isEmpty());
        QCOMPARE(sched->state(), State::Offline);
    }

    void networkBackReconnectsPersistent()
    {
        settlePersistent();
        sched->setNetwork(Sync::Network::Offline);
        core->connection(u"offline"_s);
        log.clear();
        sched->setNetwork(Sync::Network::Online);
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"connect:persistent"_s});
        QCOMPARE(sched->state(), State::Connected);
    }

    void networkBackFetchesInSparseMode()
    {
        settleSparse();
        sched->setNetwork(Sync::Network::Offline);
        QCOMPARE(sched->state(), State::Offline);
        log.clear();
        sched->setNetwork(Sync::Network::Online);
        QCOMPARE(sched->state(), State::Fetching);
        QVERIFY(log.contains(u"connect:drain"_s));
        QCOMPARE(sleep->activeBlockers, 1);
    }

    void beforeSleepDisconnectsAndReleasesDelay()
    {
        settlePersistent();
        sched->prepareForSleep();
        QCOMPARE(log, QStringList{u"disconnect"_s});
        QCOMPARE(sched->state(), State::Suspending);
        QCOMPARE(sleep->delayReleases, 0);
        // The core reports offline after flushing pending sends.
        core->connection(u"offline"_s);
        QCOMPARE(sleep->delayReleases, 1);
        QCOMPARE(sched->state(), State::Asleep);
    }

    void beforeSleepGivesUpAfterTwoSeconds()
    {
        settlePersistent();
        sched->prepareForSleep();
        clock->advance(1999);
        QCOMPARE(sleep->delayReleases, 0);
        clock->advance(1);
        QCOMPARE(sleep->delayReleases, 1);
        QCOMPARE(sched->state(), State::Asleep);
    }

    void beforeSleepWhileIdleReleasesAtOnce()
    {
        settleSparse();
        sched->prepareForSleep();
        QCOMPARE(log, QStringList{u"release-delay"_s});
        QCOMPARE(sched->state(), State::Asleep);
    }

    void beforeSleepEndsRunningFetch()
    {
        startBackground(Sync::Mode::Sparse);
        QCOMPARE(sleep->activeBlockers, 1);
        sched->prepareForSleep();
        QCOMPARE(sleep->activeBlockers, 0);
        QVERIFY(log.contains(u"disconnect"_s));
    }

    void afterResumeConnectsAndFetches()
    {
        settlePersistent();
        goToSleep();
        clock->sleepFor(30 * Minute);
        sched->resumed();
        QCOMPARE(log, (QStringList{u"block"_s, u"connect:persistent"_s}));
        QCOMPARE(sched->state(), State::Fetching);
        core->connection(u"online"_s);
        core->emitEvent(u"queue_empty"_s);
        QCOMPARE(sleep->activeBlockers, 0);
        QCOMPARE(sched->state(), State::Connected);
        QVERIFY(log.contains(u"wake+15"_s));
    }

    void resumeNotificationsAreDeduplicated()
    {
        settleSparse();
        goToSleep();
        sched->resumed();
        sched->wakeupFired();
        sched->resumed();
        QCOMPARE(log.count(u"block"_s), 1);
        QCOMPARE(log.count(u"connect:drain"_s), 1);
    }

    // Scheduled wakeup -> fetch -> next wakeup planned -> inhibitor released -> sleep -> next wakeup.
    void scheduledWakeupCycle()
    {
        settleSparse();
        QVERIFY(wakeup->scheduled.isValid());
        goToSleep();

        for (int round = 0; round < 2; ++round) {
            clock->sleepFor(15 * Minute);
            // PowerDevil's callback may arrive before logind's PrepareForSleep(false).
            wakeup->fire();
            QCOMPARE(sched->state(), State::Fetching);
            QCOMPARE(log, (QStringList{u"block"_s, u"connect:drain"_s}));
            core->connection(u"online"_s);
            core->emitEvent(u"notify"_s, QJsonObject{{u"thread"_s, u"c:x"_s}});
            clock->advance(3000);
            core->emitEvent(u"queue_empty"_s);
            QCOMPARE(log, (QStringList{u"block"_s, u"connect:drain"_s, u"wake+15"_s, u"unblock"_s}));
            QCOMPARE(sleep->activeBlockers, 0);
            QCOMPARE(sched->state(), State::Idle);
            sched->resumed(); // late logind signal: same wakeup
            QCOMPARE(log.count(u"block"_s), 1);
            core->connection(u"offline"_s);
            log.clear();
            sched->prepareForSleep();
            QCOMPARE(log, QStringList{u"release-delay"_s});
            log.clear();
        }
    }

    void fetchDeadlineIs45Seconds()
    {
        settleSparse();
        wakeup->fire();
        QSignalSpy finished(sched.get(), &SyncScheduler::fetchFinished);
        core->connection(u"online"_s);
        clock->advance(44'999);
        QCOMPARE(sleep->activeBlockers, 1);
        clock->advance(1);
        QCOMPARE(sleep->activeBlockers, 0);
        QCOMPARE(finished.size(), 1);
        QCOMPARE(finished.at(0).at(0).toBool(), false);
        QCOMPARE(log, (QStringList{u"block"_s, u"connect:drain"_s, u"wake+15"_s, u"unblock"_s, u"disconnect"_s}));
        QCOMPARE(sched->state(), State::Idle);
    }

    void wakeupWithoutNetworkWaitsBriefly()
    {
        settleSparse();
        sched->setNetwork(Sync::Network::Offline);
        log.clear();
        wakeup->fire();
        QCOMPARE(log, QStringList{u"block"_s});
        clock->advance(10'000);
        // No network: give up quickly and wake four times less often.
        QCOMPARE(log, (QStringList{u"block"_s, u"wake+60"_s, u"unblock"_s}));
        QCOMPARE(sched->state(), State::Offline);
    }

    void networkReturningDuringWakeupFetches()
    {
        settleSparse();
        sched->setNetwork(Sync::Network::Offline);
        log.clear();
        wakeup->fire();
        clock->advance(3000);
        sched->setNetwork(Sync::Network::Online);
        QCOMPARE(log, (QStringList{u"block"_s, u"connect:drain"_s}));
        clock->advance(44'000);
        QCOMPARE(sleep->activeBlockers, 1);
        core->emitEvent(u"queue_empty"_s);
        QCOMPARE(sleep->activeBlockers, 0);
    }

    void networkDropDuringFetchShortensIt()
    {
        settleSparse();
        wakeup->fire();
        clock->advance(1000);
        sched->setNetwork(Sync::Network::Offline);
        QVERIFY(log.contains(u"disconnect"_s));
        clock->advance(10'000);
        QCOMPARE(sleep->activeBlockers, 0);
    }

    // ---- failures ----

    void backoffAfterConnectionFailure()
    {
        settlePersistent();
        core->connection(u"offline"_s, u"timeout"_s);
        QCOMPARE(sched->state(), State::Backoff);
        QVERIFY(log.filter(u"connect"_s).isEmpty());
        clock->advance(4999);
        QVERIFY(log.filter(u"connect"_s).isEmpty());
        clock->advance(1);
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"connect:persistent"_s});
        QCOMPARE(sched->state(), State::Connected);

        log.clear();
        core->connection(u"offline"_s, u"timeout"_s);
        clock->advance(9999);
        QVERIFY(log.filter(u"connect"_s).isEmpty());
        clock->advance(1);
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"connect:persistent"_s});
    }

    void backoffIsCappedAt15Minutes()
    {
        settlePersistent();
        // Without wakeups, so only the backoff drives reconnects.
        sched->setWakeIntervalMinutes(0);
        for (int i = 0; i < 12; ++i) {
            core->connection(u"offline"_s, u"refused"_s);
            clock->advance(15 * Minute);
        }
        log.clear();
        core->connection(u"offline"_s, u"refused"_s);
        clock->advance(15 * Minute - 1);
        QVERIFY(log.filter(u"connect"_s).isEmpty());
        clock->advance(1);
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"connect:persistent"_s});
    }

    void networkChangeRetriesImmediately()
    {
        settlePersistent();
        core->connection(u"offline"_s, u"timeout"_s);
        core->connection(u"offline"_s, u"timeout"_s); // duplicates are harmless
        clock->advance(5000);
        core->connection(u"offline"_s, u"timeout"_s);
        log.clear();
        sched->networkChanged();
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"connect:persistent"_s});
        // Backoff starts over.
        core->connection(u"offline"_s, u"timeout"_s);
        log.clear();
        clock->advance(5000);
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"connect:persistent"_s});
    }

    void backoffResetsOnlyAfterQueueEmpty()
    {
        settlePersistent();
        core->connection(u"offline"_s, u"x"_s);
        clock->advance(5000);
        core->connection(u"online"_s);
        core->connection(u"offline"_s, u"x"_s);
        log.clear();
        clock->advance(9999);
        QVERIFY(log.filter(u"connect"_s).isEmpty());
        clock->advance(1);
        core->connection(u"online"_s);
        core->emitEvent(u"queue_empty"_s);
        core->connection(u"offline"_s, u"x"_s);
        log.clear();
        clock->advance(5000);
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"connect:persistent"_s});
    }

    void openingWindowRetriesAtOnce()
    {
        settlePersistent();
        core->connection(u"offline"_s, u"timeout"_s);
        log.clear();
        sched->setWindowVisible(true);
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"connect:persistent"_s});
    }

    // ---- interval ----

    void intervalStretching()
    {
        settleSparse();
        QCOMPARE(sched->effectiveIntervalMs(), 15 * Minute);
        sched->setPower(Sync::Power::Low);
        QCOMPARE(sched->effectiveIntervalMs(), 30 * Minute);
        sched->setPower(Sync::Power::Critical);
        QCOMPARE(sched->effectiveIntervalMs(), 60 * Minute);
        sched->setLowBatteryStretch(false);
        QCOMPARE(sched->effectiveIntervalMs(), 15 * Minute);
        sched->setNetwork(Sync::Network::Offline);
        QCOMPARE(sched->effectiveIntervalMs(), 60 * Minute);
        sched->setWakeIntervalMinutes(60);
        sched->setLowBatteryStretch(true);
        // 60 min x 4 (critical) x 4 (offline) is capped at 4 h.
        QCOMPARE(sched->effectiveIntervalMs(), 240 * Minute);
    }

    void nightStretch()
    {
        clock->setWallStart(QDateTime(QDate(2026, 11, 26), QTime(2, 0)));
        settleSparse();
        QCOMPARE(sched->effectiveIntervalMs(), 60 * Minute);
        sched->setNightStretch(false);
        QCOMPARE(sched->effectiveIntervalMs(), 15 * Minute);
        sched->setNightStretch(true);
        sched->setNightHours(1, 2); // 02:00 is outside [1, 2)
        QCOMPARE(sched->effectiveIntervalMs(), 15 * Minute);
    }

    void intervalChangeKeepsPlanBase()
    {
        settleSparse();
        clock->advance(10 * Minute);
        log.clear();
        sched->setWakeIntervalMinutes(30);
        // Planned 10 min ago: next sync 20 min from now.
        QCOMPARE(log, QStringList{u"wake+20"_s});
        sched->setWakeIntervalMinutes(5);
        // Overdue: sync right away.
        QCOMPARE(sched->nextSync(), clock->now().addMSecs(1000));
    }

    void intervalZeroDisablesWakeups()
    {
        settleSparse();
        sched->setWakeIntervalMinutes(0);
        QCOMPARE(log, QStringList{u"clear-wake"_s});
        QVERIFY(!sched->nextSync().isValid());
        log.clear();
        clock->advance(24 * 3600'000);
        QVERIFY(log.isEmpty());
    }

    // A scheduled message due before the next regular fetch: the wakeup comes at its time, then the regular plan.
    void scheduledMessageWakesAtItsTime()
    {
        settleSparse();
        QCOMPARE(log, QStringList{});
        const auto at = [this](qint64 ms) {
            return QJsonObject{{u"thread"_s, u"c:x"_s}, {u"next"_s, clock->now().addMSecs(ms).toMSecsSinceEpoch()}};
        };
        core->emitEvent(u"scheduled"_s, at(5 * Minute));
        QCOMPARE(log, QStringList{u"wake+5"_s});
        // A later one does not delay the regular fetch.
        core->emitEvent(u"scheduled"_s, at(40 * Minute));
        QCOMPARE(log, (QStringList{u"wake+5"_s, u"wake+15"_s}));
        core->emitEvent(u"scheduled"_s, at(5 * Minute));
        goToSleep();
        clock->sleepFor(5 * Minute);
        wakeup->fire();
        QCOMPARE(log, (QStringList{u"block"_s, u"connect:drain"_s}));
        core->connection(u"online"_s);
        // The core sent the message on connect and reports the list empty.
        core->emitEvent(u"scheduled"_s, QJsonObject{{u"thread"_s, u"c:x"_s}, {u"next"_s, 0}});
        core->emitEvent(u"queue_empty"_s);
        QCOMPARE(log.mid(2), (QStringList{u"wake+10"_s, u"wake+15"_s, u"unblock"_s}));
        // Also without regular wakeups.
        log.clear();
        sched->setWakeIntervalMinutes(0);
        QCOMPARE(log, QStringList{u"clear-wake"_s});
        core->emitEvent(u"scheduled"_s, at(90 * Minute));
        QCOMPARE(log, (QStringList{u"clear-wake"_s, u"wake+90"_s}));
    }

    void ownTimerWithoutWakeupControl()
    {
        make(false);
        settleSparse();
        clock->advance(15 * Minute - 1);
        QVERIFY(log.isEmpty());
        clock->advance(1);
        QCOMPARE(log, (QStringList{u"block"_s, u"connect:drain"_s}));
    }

    void ownTimerAsSafetyNet()
    {
        settleSparse();
        // The scheduled wakeup never arrives (e.g. PowerDevil without CAP_WAKE_ALARM and the system stayed awake).
        clock->advance(16 * Minute - 1);
        QVERIFY(log.isEmpty());
        clock->advance(1);
        QCOMPARE(log, (QStringList{u"block"_s, u"connect:drain"_s}));
    }

    void wakeupAvailabilityChangeReschedules()
    {
        wakeup->available = false;
        settleSparse();
        QVERIFY(log.filter(u"wake"_s).isEmpty());
        clock->advance(5 * Minute);
        wakeup->setAvailable(true);
        QCOMPARE(log, QStringList{u"wake+10"_s});
    }

    void wakeupWhileConnectedOnlyReplans()
    {
        settlePersistent();
        clock->advance(15 * Minute);
        log.clear();
        wakeup->fire();
        QCOMPARE(log, QStringList{u"wake+15"_s});
        QCOMPARE(sched->state(), State::Connected);
    }

    // ---- other inputs ----

    void hiddenWindowKeepsConnectionForGracePeriod()
    {
        settleSparse();
        sched->setWindowVisible(true);
        QCOMPARE(log, QStringList{u"connect:persistent"_s});
        log.clear();
        sched->setWindowVisible(false);
        clock->advance(59'999);
        QVERIFY(log.isEmpty());
        clock->advance(1);
        QCOMPARE(log, QStringList{u"disconnect"_s});
        QCOMPARE(sched->state(), State::Idle);
    }

    void becomingVisibleDuringFetchSwitchesToPersistent()
    {
        startBackground(Sync::Mode::Sparse);
        log.clear();
        sched->setWindowVisible(true);
        QCOMPARE(log, QStringList{u"connect:persistent"_s});
        core->emitEvent(u"queue_empty"_s);
        QCOMPARE(sched->state(), State::Connected);
        QVERIFY(!log.contains(u"disconnect"_s));
    }

    void noConnectionWithoutAccount()
    {
        sched->setNetwork(Sync::Network::Online);
        sched->setWindowVisible(true);
        sched->start();
        QVERIFY(log.filter(u"connect"_s).isEmpty());
        core->emitEvent(u"account_state"_s, QJsonObject{{u"state"_s, u"registered"_s}});
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"connect:persistent"_s});
        core->emitEvent(u"account_state"_s, QJsonObject{{u"state"_s, u"unregistered"_s}});
        QVERIFY(log.contains(u"disconnect"_s));
    }

    // Not set up yet, or the core did not start: no scheduled wakeups and no own timer, so the phone is not woken
    // for nothing. Wakeups start with a registered account and stop again when it goes away.
    void noWakeupsWithoutAccount()
    {
        sched->setMode(Sync::Mode::Sparse);
        sched->setNetwork(Sync::Network::Online);
        sched->start();
        QVERIFY(!sched->nextSync().isValid());
        QVERIFY(log.filter(u"wake+"_s).isEmpty());
        QVERIFY(!wakeup->scheduled.isValid());
        sched->setPower(Sync::Power::Low);
        sched->setWakeIntervalMinutes(30);
        sched->prepareForSleep();
        sched->resumed();
        clock->advance(24 * 3600'000);
        QVERIFY2(log.filter(u"wake+"_s).isEmpty(), qPrintable(log.join(u' ')));
        QVERIFY(log.filter(u"connect"_s).isEmpty());
        QCOMPARE(sleep->activeBlockers, 0);

        log.clear();
        core->emitEvent(u"account_state"_s, QJsonObject{{u"state"_s, u"registered"_s}});
        QVERIFY(sched->nextSync().isValid());
        QVERIFY(wakeup->scheduled.isValid());

        log.clear();
        core->emitEvent(u"account_state"_s, QJsonObject{{u"state"_s, u"unregistered"_s}});
        QVERIFY(!sched->nextSync().isValid());
        QVERIFY(!wakeup->scheduled.isValid());
        log.clear();
        clock->advance(24 * 3600'000);
        QVERIFY2(log.filter(u"wake+"_s).isEmpty() && log.filter(u"connect"_s).isEmpty(), qPrintable(log.join(u' ')));
    }

    void lowBatteryTurnsPersistentIntoSparse()
    {
        settlePersistent();
        sched->setPower(Sync::Power::Low);
        QCOMPARE(log, (QStringList{u"wake+30"_s, u"disconnect"_s}));
        QCOMPARE(sched->state(), State::Idle);
        sched->setPower(Sync::Power::External);
        QVERIFY(log.contains(u"connect:persistent"_s));
    }

    void modeSwitch()
    {
        settlePersistent();
        sched->setMode(Sync::Mode::Sparse);
        QCOMPARE(log, QStringList{u"disconnect"_s});
        sched->setMode(Sync::Mode::Persistent);
        QCOMPARE(log, (QStringList{u"disconnect"_s, u"connect:persistent"_s}));
    }

    void unannouncedSleepReconnects()
    {
        settlePersistent();
        clock->sleepFor(60 * Minute);
        sched->resumed();
        QCOMPARE(log, (QStringList{u"disconnect"_s, u"block"_s, u"connect:persistent"_s}));
        QCOMPARE(sched->state(), State::Fetching);
    }

    void worksWithoutSleepControl()
    {
        make(true, false);
        settlePersistent();
        sched->prepareForSleep();
        core->connection(u"offline"_s);
        QCOMPARE(sched->state(), State::Asleep);
        sched->resumed();
        QCOMPARE(sched->state(), State::Fetching);
        core->emitEvent(u"queue_empty"_s);
        QCOMPARE(sched->state(), State::Connected);
    }

    // The offline of the own disconnect is no loss, also when the next connect is already on its way.
    void ownDisconnectIsNoLoss()
    {
        settlePersistent();
        clock->sleepFor(60 * Minute);
        sched->resumed();
        log.clear();
        core->connection(u"offline"_s);
        QCOMPARE(sched->state(), State::Fetching);
        QVERIFY(!sched->retryAt().isValid());
        QVERIFY(log.isEmpty());
        core->connection(u"connecting"_s);
        core->connection(u"online"_s);
        core->emitEvent(u"queue_empty"_s);
        QCOMPARE(sched->state(), State::Connected);
        QVERIFY(log.filter(u"connect"_s).isEmpty());
    }

    // Wake, sleep and wake again before the core answered: its events come in the order of the commands, the
    // offline of our disconnect between the two connections is no loss.
    void quickSleepAndWakeIsNoLoss()
    {
        settlePersistent();
        goToSleep();
        log.clear();
        sched->resumed();
        sched->prepareForSleep();
        sched->resumed();
        QCOMPARE(log.filter(u"connect"_s),
                 (QStringList{u"connect:persistent"_s, u"disconnect"_s, u"connect:persistent"_s}));
        core->connection(u"connecting"_s);
        core->connection(u"offline"_s);
        core->connection(u"connecting"_s);
        QVERIFY(!sched->retryAt().isValid());
        core->connection(u"online"_s);
        core->emitEvent(u"queue_empty"_s);
        QCOMPARE(sched->state(), State::Connected);
        QCOMPARE(log.filter(u"connect"_s).size(), 3);
    }

    // An offline without an error and without a disconnect of ours is a loss.
    void unexpectedOfflineIsLoss()
    {
        settlePersistent();
        core->connection(u"offline"_s);
        QCOMPARE(sched->state(), State::Backoff);
        QVERIFY(sched->retryAt().isValid());
    }

    // An offline with an error is a loss even while a disconnect of ours is pending.
    void offlineWithErrorIsLossDespiteDisconnect()
    {
        settlePersistent();
        sched->mediumChanged();
        log.clear();
        core->connection(u"offline"_s, u"timeout"_s);
        QCOMPARE(sched->state(), State::Backoff);
    }

    // ---- medium and fetch on request ----

    void mediumChangeReconnectsPersistent()
    {
        settlePersistent();
        sched->mediumChanged();
        QCOMPARE(log.filter(u"connect"_s), (QStringList{u"disconnect"_s, u"connect:persistent"_s}));
        // The old connection reports offline for our disconnect; no backoff, no further connect.
        core->connection(u"offline"_s);
        QCOMPARE(sched->state(), State::Connected);
        QVERIFY(!sched->retryAt().isValid());
        core->connection(u"connecting"_s);
        core->connection(u"online"_s);
        core->emitEvent(u"queue_empty"_s);
        QCOMPARE(log.filter(u"connect"_s), (QStringList{u"disconnect"_s, u"connect:persistent"_s}));
        QCOMPARE(sched->state(), State::Connected);
    }

    void mediumChangeIgnoredWithoutConnection()
    {
        settleSparse();
        sched->mediumChanged();
        QVERIFY(log.isEmpty());
        QCOMPARE(sched->state(), State::Idle);

        // Persistent wanted, but the core is not online yet: nothing to rebuild.
        make();
        startBackground(Sync::Mode::Persistent);
        log.clear();
        sched->mediumChanged();
        QVERIFY(log.isEmpty());
    }

    void mediumChangeDuringBackoffRetries()
    {
        settlePersistent();
        core->connection(u"offline"_s, u"timeout"_s);
        QCOMPARE(sched->state(), State::Backoff);
        log.clear();
        sched->mediumChanged();
        QCOMPARE(log, QStringList{u"connect:persistent"_s});
        QCOMPARE(sched->state(), State::Connected);
        QVERIFY(!sched->retryAt().isValid());
    }

    void fetchNowInSparseMode()
    {
        settleSparse();
        QSignalSpy status(sched.get(), &SyncScheduler::statusChanged);
        sched->fetchNow();
        QCOMPARE(log, (QStringList{u"block"_s, u"connect:drain"_s}));
        QCOMPARE(sched->state(), State::Fetching);
        QVERIFY(sched->syncing());
        QVERIFY(status.size() >= 1);
        const QDateTime before = sched->lastSync();
        clock->advance(1000);
        core->connection(u"draining"_s);
        core->emitEvent(u"queue_empty"_s);
        core->connection(u"offline"_s);
        QCOMPARE(sched->state(), State::Idle);
        QVERIFY(!sched->syncing());
        QVERIFY(sched->lastSync() > before);
        QCOMPARE(sleep->activeBlockers, 0);
    }

    void fetchNowWhileConnectedOnlyMarksSynced()
    {
        settlePersistent();
        clock->advance(1000);
        QSignalSpy last(sched.get(), &SyncScheduler::lastSyncChanged);
        sched->fetchNow();
        QVERIFY(log.filter(u"connect"_s).isEmpty());
        QCOMPARE(last.size(), 1);
        QCOMPARE(sched->state(), State::Connected);
    }

    void fetchNowAsleepResumes()
    {
        settleSparse();
        goToSleep();
        sched->fetchNow();
        QCOMPARE(sched->state(), State::Fetching);
        QCOMPARE(log.filter(u"connect"_s), QStringList{u"connect:drain"_s});
    }

    void fetchNowBeforeStartDoesNothing()
    {
        sched->setNetwork(Sync::Network::Online);
        sched->setAccountReady(true);
        log.clear();
        sched->fetchNow();
        QVERIFY(log.isEmpty());
    }

    void stateSignal()
    {
        QSignalSpy spy(sched.get(), &SyncScheduler::stateChanged);
        sched->setNetwork(Sync::Network::Offline);
        QCOMPARE(spy.size(), 1);
        QCOMPARE(spy.at(0).at(0).value<State>(), State::Offline);
    }

    // ---- runs handed out by a service (lull) ----

    void managedAsksForKeepaliveIntervalAndPlansNoWakeups()
    {
        make();
        runs = std::make_unique<FakeRuns>(&log);
        sched->setRunControl(runs.get());
        startBackground(Sync::Mode::Persistent);
        QVERIFY(log.contains(u"request:85"_s));
        QVERIFY(log.filter(u"wake+"_s).isEmpty());
        QVERIFY(!wakeup->scheduled.isValid());
        // In sparse mode the fetch interval is asked for.
        sched->setMode(Sync::Mode::Sparse);
        sched->setWakeIntervalMinutes(30);
        QCOMPARE(runs->requested, 30 * Minute);
    }

    void shortRunsKeepTheConnectionThroughSleep()
    {
        settleManaged(60'000);
        sched->prepareForSleep();
        // No disconnect: the core only comes to rest, then the suspend goes on.
        QCOMPARE(log, (QStringList{u"keepalive"_s}));
        QCOMPARE(core->commands.last().value(u"ping"_s).toBool(), false);
        QCOMPARE(sched->state(), State::Suspending);
        core->result(true);
        QCOMPARE(sched->state(), State::Asleep);
        QCOMPARE(sleep->delayReleases, 1);
        log.clear();

        // A run: one keepalive to the server, done when it answered. Nothing is fetched or opened.
        clock->sleepFor(60'000);
        runs->fire();
        QCOMPARE(log, (QStringList{u"keepalive"_s}));
        QCOMPARE(core->commands.last().value(u"ping"_s).toBool(), true);
        core->result(true);
        QCOMPARE(log, (QStringList{u"keepalive"_s, u"done:1"_s}));
        QCOMPARE(sched->state(), State::Connected);
        QCOMPARE(sleep->activeBlockers, 0);
        log.clear();

        // The notice of the resume that follows the run does not start anything again.
        sched->resumed();
        QVERIFY(log.isEmpty());
    }

    void runForDataEndsWhenTheCoreIsDone()
    {
        settleManaged(60'000);
        goToSleepKept();
        runs->fire(SyncRun::Reason::Data, 15'000);
        QCOMPARE(log, (QStringList{u"keepalive"_s}));
        clock->advance(800);
        QVERIFY(!log.contains(u"done:1"_s));
        core->result(true);
        QVERIFY(log.contains(u"done:1"_s));
    }

    void deadConnectionIsOpenedAnewInTheRun()
    {
        settleManaged(60'000);
        goToSleepKept();
        runs->extension = 10'000;
        runs->fire();
        core->result(false);
        QCOMPARE(log, (QStringList{u"keepalive"_s, u"disconnect"_s, u"connect:persistent"_s}));
        log.clear();
        core->connection(u"offline"_s);
        core->connection(u"connecting"_s);
        // The time of the run runs out while connecting: more is asked for once.
        clock->advance(2'700);
        QCOMPARE(log, (QStringList{u"extend:1"_s}));
        log.clear();
        core->connection(u"online"_s);
        core->emitEvent(u"queue_empty"_s);
        // The core comes to rest before the run is answered.
        QCOMPARE(log, (QStringList{u"keepalive"_s}));
        QCOMPARE(core->commands.last().value(u"ping"_s).toBool(), false);
        core->result(true);
        QCOMPARE(log, (QStringList{u"keepalive"_s, u"done:1"_s}));
        QCOMPARE(sched->state(), State::Connected);
    }

    void runIsAnsweredWhenItsTimeIsOver()
    {
        settleManaged(60'000);
        goToSleepKept();
        runs->fire();
        core->result(false);
        log.clear();
        clock->advance(2'700);
        // No more time granted: the run is answered, the connection attempt goes on in the next run.
        QCOMPARE(log, (QStringList{u"extend:1"_s, u"done:1"_s}));
    }

    void longRunsDisconnectForSleepAndFetch()
    {
        settleManaged(15 * Minute);
        sched->prepareForSleep();
        QCOMPARE(log, (QStringList{u"disconnect"_s}));
        core->connection(u"offline"_s);
        QCOMPARE(sched->state(), State::Asleep);
        log.clear();

        clock->sleepFor(15 * Minute);
        runs->fire(SyncRun::Reason::Window, 15'000);
        QVERIFY(log.contains(u"connect:persistent"_s));
        QCOMPARE(sched->state(), State::Fetching);
        core->connection(u"connecting"_s);
        core->connection(u"online"_s);
        log.clear();
        core->emitEvent(u"queue_empty"_s);
        QVERIFY(log.contains(u"done:1"_s));
        QVERIFY(log.filter(u"wake+"_s).isEmpty());
    }

    void fetchInARunEndsWithItsTime()
    {
        settleManaged(15 * Minute);
        sched->prepareForSleep();
        core->connection(u"offline"_s);
        runs->fire(SyncRun::Reason::Window, 15'000);
        core->connection(u"connecting"_s);
        log.clear();
        QSignalSpy finished(sched.get(), &SyncScheduler::fetchFinished);
        clock->advance(14'700);
        QCOMPARE(finished.size(), 1);
        QCOMPARE(finished.at(0).at(0).toBool(), false);
        QVERIFY(log.contains(u"extend:1"_s));
        QVERIFY(log.contains(u"done:1"_s));
    }

    void networkChangeBeforeSleepMovesAKeptConnection()
    {
        settleManaged(60'000);
        goToSleepKept();
        runs->fire(SyncRun::Reason::NetworkChange, 4'000);
        QCOMPARE(log, (QStringList{u"disconnect"_s, u"connect:persistent"_s}));
        log.clear();
        core->connection(u"offline"_s);
        core->connection(u"connecting"_s);
        core->connection(u"online"_s);
        core->emitEvent(u"queue_empty"_s);
        core->result(true);
        QCOMPARE(log, (QStringList{u"keepalive"_s, u"done:1"_s}));
        QCOMPARE(sched->state(), State::Asleep);
    }

    void networkChangeWithoutKeptConnectionIsAnsweredAtOnce()
    {
        settleManaged(15 * Minute);
        sched->prepareForSleep();
        core->connection(u"offline"_s);
        log.clear();
        runs->fire(SyncRun::Reason::NetworkChange, 4'000);
        QCOMPARE(log, (QStringList{u"done:1"_s}));
    }

    void scheduledMessageGoesToTheRunService()
    {
        settleManaged(60'000);
        sched->setDeadline(clock->now().addSecs(600));
        QVERIFY(log.contains(u"time"_s));
        QVERIFY(log.filter(u"wake+"_s).isEmpty());
        sched->setDeadline({});
        QVERIFY(log.contains(u"no-time"_s));
    }

    void withoutTheServiceOwnWakeupsAreBack()
    {
        settleManaged(60'000);
        runs->set(false, 0);
        QVERIFY(!log.filter(u"wake+"_s).isEmpty());
        // And nothing is kept for the sleep.
        log.clear();
        sched->prepareForSleep();
        QCOMPARE(log.filter(u"disconnect"_s).size(), 1);
        log.clear();
        core->connection(u"offline"_s);
        // The service comes back: its runs replace the wakeup.
        sched->resumed();
        core->connection(u"connecting"_s);
        core->connection(u"online"_s);
        core->emitEvent(u"queue_empty"_s);
        log.clear();
        runs->set(true, 60'000);
        QVERIFY(log.contains(u"clear-wake"_s));
    }
};

QTEST_GUILESS_MAIN(TestSyncScheduler)
#include "test_syncscheduler.moc"

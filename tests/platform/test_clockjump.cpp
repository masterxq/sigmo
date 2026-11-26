// SPDX-License-Identifier: AGPL-3.0-or-later
#include "Fakes.h"
#include "platform/ClockJumpDetector.h"

#include <QSignalSpy>
#include <QTest>

class TestClockJump : public QObject
{
    Q_OBJECT

    qint64 mono = 1'000'000;
    qint64 boot = 1'500'000; // already slept 500 s before the detector started
    VirtualClock clock;

    std::unique_ptr<ClockJumpDetector> make()
    {
        return std::make_unique<ClockJumpDetector>(
            [this] {
                return mono;
            },
            [this] {
                return boot;
            },
            &clock);
    }

    void awake(qint64 ms)
    {
        mono += ms;
        boot += ms;
        clock.advance(ms);
    }
    void suspended(qint64 ms)
    {
        boot += ms;
    }

private Q_SLOTS:
    void noJumpWhileAwake()
    {
        auto d = make();
        QSignalSpy spy(d.get(), &ClockJumpDetector::sleepDetected);
        awake(3600'000);
        QCOMPARE(d->check(), 0);
        QCOMPARE(spy.size(), 0);
    }

    void detectsSleep()
    {
        auto d = make();
        QSignalSpy spy(d.get(), &ClockJumpDetector::sleepDetected);
        awake(1000);
        suspended(20 * 60'000);
        awake(10);
        QCOMPARE(d->check(), 20 * 60'000);
        QCOMPARE(spy.size(), 1);
        QCOMPARE(spy.at(0).at(0).toLongLong(), 20 * 60'000);
        // Reported once.
        QCOMPARE(d->check(), 0);
        QCOMPARE(spy.size(), 1);
    }

    void ignoresSmallDrift()
    {
        auto d = make();
        suspended(2'000);
        QCOMPARE(d->check(), 0);
        suspended(1'500);
        // Small amounts add up until the threshold is reached.
        QCOMPARE(d->check(), 3'500);
    }

    void thresholdConfigurable()
    {
        auto d = make();
        d->setThresholdMs(60'000);
        suspended(30'000);
        QCOMPARE(d->check(), 0);
        suspended(30'000);
        QCOMPARE(d->check(), 60'000);
    }

    void rebaseForgetsReportedSleep()
    {
        auto d = make();
        suspended(600'000);
        d->rebase();
        QCOMPARE(d->check(), 0);
    }

    void pollingChecksPeriodically()
    {
        auto d = make();
        QSignalSpy spy(d.get(), &ClockJumpDetector::sleepDetected);
        d->setPollIntervalMs(60'000);
        d->setPolling(true);
        QVERIFY(d->isPolling());
        awake(30'000);
        suspended(900'000);
        // The poll timer runs on monotonic time, which did not advance while suspended.
        QCOMPARE(spy.size(), 0);
        awake(30'000);
        QCOMPARE(spy.size(), 1);
        QCOMPARE(spy.at(0).at(0).toLongLong(), 900'000);
        awake(600'000);
        QCOMPARE(spy.size(), 1);
        d->setPolling(false);
        suspended(900'000);
        awake(600'000);
        QCOMPARE(spy.size(), 1);
    }

    void systemClocksAreConsistent()
    {
        ClockJumpDetector d;
        const qint64 m = ClockJumpDetector::monotonicNowMs();
        const qint64 b = ClockJumpDetector::boottimeNowMs();
        QVERIFY(m > 0);
        QVERIFY(b >= m);
        QCOMPARE(d.check(), 0);
    }
};

QTEST_GUILESS_MAIN(TestClockJump)
#include "test_clockjump.moc"

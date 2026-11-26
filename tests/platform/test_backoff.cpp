// SPDX-License-Identifier: AGPL-3.0-or-later
#include "sync/Backoff.h"

#include <QTest>

class TestBackoff : public QObject
{
    Q_OBJECT

private Q_SLOTS:
    void nominalSequence()
    {
        Backoff b(Backoff::Params{}, [] {
            return 0.5;
        });
        const QList<qint64> expected{5'000, 10'000, 20'000, 40'000, 80'000, 160'000, 320'000, 640'000, 900'000, 900'000};
        for (qint64 e : expected) {
            QCOMPARE(b.next(), e);
        }
    }

    void staysWithinBounds()
    {
        for (double r : {0.0, 0.25, 0.999999}) {
            Backoff b(Backoff::Params{}, [r] {
                return r;
            });
            for (int i = 0; i < 40; ++i) {
                const qint64 d = b.next();
                QVERIFY2(d >= 5'000 && d <= 900'000, qPrintable(QString::number(d)));
            }
        }
    }

    void jitterSpreadsDelays()
    {
        Backoff low(Backoff::Params{}, [] {
            return 0.0;
        });
        Backoff high(Backoff::Params{}, [] {
            return 0.999999;
        });
        for (int i = 0; i < 3; ++i) {
            low.next();
            high.next();
        }
        // Fourth attempt: nominal 40 s, +-25 %.
        QCOMPARE(low.next(), 30'000);
        QCOMPARE(high.next(), 50'000);
    }

    void defaultRandomIsWithinRange()
    {
        Backoff b;
        for (int i = 0; i < 100; ++i) {
            const qint64 nominal = b.nominal();
            const qint64 d = b.next();
            QVERIFY(d >= std::max<qint64>(5'000, nominal * 3 / 4));
            QVERIFY(d <= std::min<qint64>(900'000, nominal * 5 / 4));
        }
    }

    void reset()
    {
        Backoff b(Backoff::Params{}, [] {
            return 0.5;
        });
        b.next();
        b.next();
        QCOMPARE(b.attempts(), 2);
        b.reset();
        QCOMPARE(b.attempts(), 0);
        QCOMPARE(b.next(), 5'000);
    }

    void attemptsStopAtCap()
    {
        Backoff b(Backoff::Params{}, [] {
            return 0.5;
        });
        for (int i = 0; i < 10'000; ++i) {
            b.next();
        }
        QVERIFY(b.attempts() < 20);
        QCOMPARE(b.next(), 900'000);
    }

    void customParams()
    {
        Backoff b(Backoff::Params{1000, 3000, 3.0, 0.0});
        QCOMPARE(b.next(), 1000);
        QCOMPARE(b.next(), 3000);
        QCOMPARE(b.next(), 3000);
    }
};

QTEST_GUILESS_MAIN(TestBackoff)
#include "test_backoff.moc"

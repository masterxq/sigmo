// SPDX-License-Identifier: AGPL-3.0-or-later
// Manual check against the PowerDevil of the running session: schedules a wakeup about 15 s ahead, waits for the
// callback and leaves nothing scheduled. Does not suspend the system.
#include "platform/WakeupScheduler.h"

#include <QCoreApplication>
#include <QDateTime>
#include <QElapsedTimer>
#include <QTimer>

#include <cstdio>

int main(int argc, char **argv)
{
    QCoreApplication app(argc, argv);
    if (qEnvironmentVariable("SIGMO_POWERDEVIL_PROBE") != QLatin1String("1")) {
        std::fprintf(stderr, "Set SIGMO_POWERDEVIL_PROBE=1 to schedule a real wakeup through PowerDevil.\n");
        return 0;
    }
    const int lead = argc > 1 ? QByteArray(argv[1]).toInt() : 15;

    WakeupScheduler wakeup;
    QElapsedTimer elapsed;
    QDateTime target;
    int result = 1;

    QObject::connect(&wakeup, &WakeupControl::wakeupAvailableChanged, &app, [&](bool available) {
        std::printf("available: %s\n", available ? "yes" : "no");
        if (!available) {
            app.exit(2);
            return;
        }
        target = QDateTime::currentDateTime().addSecs(lead);
        elapsed.start();
        wakeup.scheduleWakeup(target);
        std::printf("scheduled for %s\n", qPrintable(target.toString(Qt::ISODateWithMs)));
        QTimer::singleShot(500, &app, [&] {
            std::printf("cookie: %u\n", wakeup.cookie());
        });
    });
    QObject::connect(&wakeup, &WakeupScheduler::scheduleFailed, &app, [&](const QString &error) {
        std::printf("schedule failed: %s\n", qPrintable(error));
        app.exit(3);
    });
    QObject::connect(&wakeup, &WakeupControl::wakeupFired, &app, [&] {
        const QDateTime now = QDateTime::currentDateTime();
        std::printf("callback after %lld ms, %lld ms after target\n", elapsed.elapsed(), target.msecsTo(now));
        result = 0;
        app.exit(0);
    });
    QTimer::singleShot((lead + 30) * 1000, &app, [&] {
        std::printf("no callback, giving up\n");
        app.exit(1);
    });
    QTimer::singleShot(5000, &app, [&] {
        if (!wakeup.isWakeupAvailable() && !elapsed.isValid()) {
            std::printf("PowerDevil not available\n");
            app.exit(2);
        }
    });

    const int code = app.exec();
    // Leaves nothing behind: clears a pending wakeup (no-op after the callback).
    wakeup.clearWakeup();
    std::printf("pending cookie after clear: %u\n", wakeup.cookie());
    return code == 0 ? result : code;
}

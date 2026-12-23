// SPDX-License-Identifier: AGPL-3.0-or-later
// Runs on a private session bus (dbus-run-session) with fake PowerDevil, logind and notification services.
#include "Fakes.h"
#include "platform/CallInhibitor.h"
#include "platform/DeviceOrientation.h"
#include "platform/LauncherBadge.h"
#include "platform/Notifier.h"
#include "platform/SleepMonitor.h"
#include "platform/TrayIndicator.h"
#include "platform/WakeupScheduler.h"

#include <KStatusNotifierItem>
#include <QDBusConnection>
#include <QDBusConnectionInterface>
#include <QDBusContext>
#include <QDBusMessage>
#include <QDBusObjectPath>
#include <QDBusUnixFileDescriptor>
#include <QJsonArray>
#include <QSet>
#include <QSignalSpy>
#include <QTest>

#include <algorithm>
#include <memory>

#include <fcntl.h>
#include <poll.h>
#include <unistd.h>

using namespace Qt::StringLiterals;

namespace
{
QDBusConnection fakeBus()
{
    return QDBusConnection::connectToBus(QDBusConnection::SessionBus, u"sigmo-test-fakes"_s);
}
}

class FakePowerDevil : public QObject
{
    Q_OBJECT
    Q_CLASSINFO("D-Bus Interface", "org.kde.Solid.PowerManagement")
public:
    struct Wakeup {
        QString service;
        QString path;
        quint64 time;
        uint cookie;
    };
    QList<Wakeup> wakeups;
    QList<int> cleared;
    uint lastCookie = 0;

    void fire(const Wakeup &w)
    {
        auto msg = QDBusMessage::createMethodCall(w.service, w.path, u"org.kde.PowerManagement"_s, u"wakeupCallback"_s);
        msg << int(w.cookie);
        fakeBus().call(msg, QDBus::NoBlock);
    }

public Q_SLOTS:
    Q_SCRIPTABLE uint scheduleWakeup(const QString &service, const QDBusObjectPath &path, qulonglong time)
    {
        wakeups.append({service, path.path(), time, ++lastCookie});
        return lastCookie;
    }
    Q_SCRIPTABLE void clearWakeup(int cookie)
    {
        cleared.append(cookie);
    }
};

class FakeLogind : public QObject
{
    Q_OBJECT
    Q_CLASSINFO("D-Bus Interface", "org.freedesktop.login1.Manager")
public:
    struct Held {
        QString mode;
        QString why;
        int readFd;
    };
    QList<Held> held;

    ~FakeLogind() override
    {
        for (const Held &h : std::as_const(held)) {
            ::close(h.readFd);
        }
    }
    // Inhibitors whose fd is still open somewhere.
    int open(const QString &mode) const
    {
        int n = 0;
        for (const Held &h : held) {
            pollfd p{h.readFd, POLLIN, 0};
            if (h.mode == mode && ::poll(&p, 1, 0) == 0) {
                ++n;
            }
        }
        return n;
    }

public Q_SLOTS:
    Q_SCRIPTABLE QDBusUnixFileDescriptor Inhibit(const QString &what, const QString &who, const QString &why, const QString &mode)
    {
        Q_UNUSED(what)
        Q_UNUSED(who)
        int fds[2];
        if (::pipe2(fds, O_CLOEXEC) != 0) {
            return {};
        }
        held.append({mode, why, fds[0]});
        QDBusUnixFileDescriptor out(fds[1]);
        ::close(fds[1]);
        return out;
    }

Q_SIGNALS:
    Q_SCRIPTABLE void PrepareForSleep(bool start);
};

// Notification server on the private bus. popupClosed() and expiryTimer() play what the Plasma 6.7 server does
// (plasma-mobile NotificationPopupManager.qml, libnotificationmanager abstractnotificationsmodel.cpp).
class FakeNotifications : public QObject, protected QDBusContext
{
    Q_OBJECT
    Q_CLASSINFO("D-Bus Interface", "org.freedesktop.Notifications")
public:
    struct Shown {
        uint id;
        uint replaces;
        QString summary;
        QString body;
        QStringList actions;
        QVariantMap hints;
        int timeout;
    };
    QList<Shown> shown;
    QList<uint> closed;
    uint lastId = 0;
    // While set, Notify answers only on releaseReplies() (a slow server).
    bool holdReplies = false;
    QList<QDBusMessage> heldReplies;

    void releaseReplies()
    {
        holdReplies = false;
        for (const QDBusMessage &m : std::exchange(heldReplies, {})) {
            fakeBus().send(m);
        }
    }

    QString actionId(uint id, const QString &label) const
    {
        for (auto it = shown.crbegin(); it != shown.crend(); ++it) {
            if (it->id == id) {
                for (int i = 0; i + 1 < it->actions.size(); i += 2) {
                    if (it->actions[i + 1] == label) {
                        return it->actions[i];
                    }
                }
            }
        }
        return {};
    }
    void invoke(uint id, const QString &action)
    {
        Q_EMIT ActivationToken(id, u"token-%1"_s.arg(id));
        Q_EMIT ActionInvoked(id, action);
    }
    void reply(uint id, const QString &text)
    {
        Q_EMIT NotificationReplied(id, text);
    }
    const Shown *latest(uint id) const
    {
        for (auto it = shown.crbegin(); it != shown.crend(); ++it) {
            if (it->id == id) {
                return &*it;
            }
        }
        return nullptr;
    }
    // The popup closed after its timeout: a resident notification only leaves the popup and keeps its actions in the
    // drawer; any other one is expired, which tells the app it is closed and drops its actions.
    void popupClosed(uint id)
    {
        if (!latest(id)->hints.value(u"resident"_s).toBool()) {
            Q_EMIT NotificationClosed(id, 1);
        }
    }
    // The server's own timer, restarted on every replacement: expires everything that has a timeout.
    void expiryTimer(uint id)
    {
        if (latest(id)->timeout != 0) {
            Q_EMIT NotificationClosed(id, 1);
        }
    }

public Q_SLOTS:
    Q_SCRIPTABLE QStringList GetCapabilities()
    {
        return {u"actions"_s, u"body"_s, u"body-markup"_s, u"inline-reply"_s, u"persistence"_s};
    }
    Q_SCRIPTABLE QString GetServerInformation(QString &vendor, QString &version, QString &specVersion)
    {
        vendor = u"test"_s;
        version = u"1"_s;
        specVersion = u"1.2"_s;
        return u"fake"_s;
    }
    Q_SCRIPTABLE uint Notify(const QString &appName,
                             uint replacesId,
                             const QString &appIcon,
                             const QString &summary,
                             const QString &body,
                             const QStringList &actions,
                             const QVariantMap &hints,
                             int timeout)
    {
        Q_UNUSED(appName)
        Q_UNUSED(appIcon)
        const uint id = replacesId ? replacesId : ++lastId;
        shown.append({id, replacesId, summary, body, actions, hints, timeout});
        if (holdReplies) {
            setDelayedReply(true);
            heldReplies.append(message().createReply(id));
        }
        return id;
    }
    Q_SCRIPTABLE void CloseNotification(uint id)
    {
        closed.append(id);
        Q_EMIT NotificationClosed(id, 3);
    }

Q_SIGNALS:
    Q_SCRIPTABLE void ActionInvoked(uint id, const QString &action);
    Q_SCRIPTABLE void ActivationToken(uint id, const QString &token);
    Q_SCRIPTABLE void NotificationClosed(uint id, uint reason);
    Q_SCRIPTABLE void NotificationReplied(uint id, const QString &text);
};

// Screen saver (PowerDevil/KScreenLocker) on the private bus: inhibitions by cookie.
class FakeScreenSaver : public QObject
{
    Q_OBJECT
    Q_CLASSINFO("D-Bus Interface", "org.freedesktop.ScreenSaver")
public:
    QSet<uint> active;
    QStringList reasons;
    uint lastCookie = 0;

public Q_SLOTS:
    Q_SCRIPTABLE uint Inhibit(const QString &application, const QString &reason)
    {
        Q_UNUSED(application)
        reasons.append(reason);
        active.insert(++lastCookie);
        return lastCookie;
    }
    Q_SCRIPTABLE void UnInhibit(uint cookie)
    {
        active.remove(cookie);
    }
};

// iio-sensor-proxy on the private bus: an accelerometer that clients claim and whose orientation changes.
class FakeSensorProxy : public QObject
{
    Q_OBJECT
    Q_CLASSINFO("D-Bus Interface", "net.hadess.SensorProxy")
    Q_PROPERTY(bool HasAccelerometer READ hasAccelerometer SCRIPTABLE true)
    Q_PROPERTY(QString AccelerometerOrientation READ orientation SCRIPTABLE true)
public:
    int claims = 0;
    QString current = u"normal"_s;
    bool hasAccelerometer() const { return true; }
    QString orientation() const { return current; }
    void turn(const QString &orientation)
    {
        current = orientation;
        auto msg = QDBusMessage::createSignal(u"/net/hadess/SensorProxy"_s, u"org.freedesktop.DBus.Properties"_s, u"PropertiesChanged"_s);
        msg << u"net.hadess.SensorProxy"_s << QVariantMap{{u"AccelerometerOrientation"_s, orientation}} << QStringList();
        fakeBus().send(msg);
    }

public Q_SLOTS:
    Q_SCRIPTABLE void ClaimAccelerometer() { ++claims; }
    Q_SCRIPTABLE void ReleaseAccelerometer() { --claims; }
};

class TestPlatformDBus : public QObject
{
    Q_OBJECT

    QVariantList m_badgeUpdate;

public Q_SLOTS:
    void onBadgeUpdate(const QString &uri, const QVariantMap &props)
    {
        m_badgeUpdate = {uri, props};
    }

private Q_SLOTS:
    void initTestCase()
    {
        if (qEnvironmentVariable("SIGMO_PRIVATE_BUS") != "1"_L1) {
            QSKIP("needs a private session bus (run through dbus-run-session, see CMakeLists.txt)");
        }
        QVERIFY(QDBusConnection::sessionBus().isConnected());
        QVERIFY(fakeBus().isConnected());
    }

    // ---- LauncherBadge ----

    void launcherBadge()
    {
        QVERIFY(QDBusConnection::sessionBus().connect(QString(),
                                                      QString(),
                                                      u"com.canonical.Unity.LauncherEntry"_s,
                                                      u"Update"_s,
                                                      this,
                                                      SLOT(onBadgeUpdate(QString, QVariantMap))));
        LauncherBadge badge;
        badge.setCount(3);
        QTRY_VERIFY(!m_badgeUpdate.isEmpty());
        QCOMPARE(m_badgeUpdate[0].toString(), u"application://org.sigmo.Sigmo.desktop"_s);
        QVariantMap props = m_badgeUpdate[1].toMap();
        QCOMPARE(props.value(u"count"_s).toLongLong(), 3);
        QCOMPARE(props.value(u"count-visible"_s).toBool(), true);
        m_badgeUpdate.clear();
        badge.setCount(0);
        QTRY_VERIFY(!m_badgeUpdate.isEmpty());
        props = m_badgeUpdate[1].toMap();
        QCOMPARE(props.value(u"count-visible"_s).toBool(), false);
    }

    // ---- WakeupScheduler ----

    void wakeupWithoutPowerDevil()
    {
        WakeupScheduler w;
        QTest::qWait(100);
        QVERIFY(!w.isWakeupAvailable());
        w.scheduleWakeup(QDateTime::currentDateTime().addSecs(60));
        QCOMPARE(w.cookie(), 0u);
    }

    void wakeupThroughPowerDevil()
    {
        FakePowerDevil pd;
        QDBusConnection bus = fakeBus();
        QVERIFY(bus.registerObject(u"/org/kde/Solid/PowerManagement"_s, &pd, QDBusConnection::ExportScriptableSlots));
        QVERIFY(bus.registerService(u"org.kde.Solid.PowerManagement"_s));

        {
            WakeupScheduler w;
            QSignalSpy available(&w, &WakeupControl::wakeupAvailableChanged);
            QSignalSpy fired(&w, &WakeupControl::wakeupFired);
            QTRY_VERIFY(w.isWakeupAvailable());

            const QDateTime at = QDateTime::currentDateTime().addSecs(600);
            w.scheduleWakeup(at);
            QTRY_COMPARE(w.cookie(), 1u);
            QCOMPARE(pd.wakeups.size(), 1);
            QCOMPARE(pd.wakeups[0].service, QDBusConnection::sessionBus().baseService());
            QCOMPARE(pd.wakeups[0].path, u"/org/sigmo/Sigmo/Wakeup"_s);
            QCOMPARE(qint64(pd.wakeups[0].time), at.toSecsSinceEpoch());

            // Rescheduling replaces the earlier wakeup.
            w.scheduleWakeup(at.addSecs(60));
            QTRY_COMPARE(w.cookie(), 2u);
            QTRY_COMPARE(pd.cleared, QList<int>{1});

            // A stale callback is ignored, the current one fires.
            pd.fire(pd.wakeups[0]);
            pd.fire(pd.wakeups[1]);
            QTRY_COMPARE(fired.size(), 1);
            QTest::qWait(50);
            QCOMPARE(fired.size(), 1);
            QCOMPARE(w.cookie(), 0u);

            // A time in the past is moved to the next second.
            w.scheduleWakeup(QDateTime::currentDateTime().addSecs(-30));
            QTRY_COMPARE(pd.wakeups.size(), 3);
            QVERIFY(qint64(pd.wakeups[2].time) > QDateTime::currentSecsSinceEpoch() - 1);

            // PowerDevil going away makes wakeups unavailable.
            QTRY_COMPARE(w.cookie(), 3u);
            QVERIFY(bus.unregisterService(u"org.kde.Solid.PowerManagement"_s));
            QTRY_VERIFY(!w.isWakeupAvailable());
            QCOMPARE(w.cookie(), 0u);

            // Coming back: the pending wakeup is scheduled again.
            QVERIFY(bus.registerService(u"org.kde.Solid.PowerManagement"_s));
            QTRY_VERIFY(w.isWakeupAvailable());
            QTRY_COMPARE(pd.wakeups.size(), 4);
            QTRY_COMPARE(w.cookie(), 4u);
        }
        // Destruction clears what is still pending.
        QTRY_VERIFY(pd.cleared.contains(4));
        bus.unregisterService(u"org.kde.Solid.PowerManagement"_s);
        bus.unregisterObject(u"/org/kde/Solid/PowerManagement"_s);
    }

    // ---- SleepMonitor ----

    void sleepMonitorWithLogind()
    {
        FakeLogind logind;
        QDBusConnection bus = fakeBus();
        QVERIFY(bus.registerObject(u"/org/freedesktop/login1"_s, &logind, QDBusConnection::ExportScriptableContents));
        QVERIFY(bus.registerService(u"org.freedesktop.login1"_s));

        // The private session bus stands in for the system bus.
        SleepMonitor monitor(QDBusConnection::sessionBus());
        QVERIFY(monitor.isAvailable());
        QTRY_VERIFY(monitor.holdsDelayInhibitor());
        QTRY_COMPARE(logind.open(u"delay"_s), 1);

        QSignalSpy about(&monitor, &SleepMonitor::aboutToSleep);
        QSignalSpy resumed(&monitor, &SleepMonitor::resumed);

        Q_EMIT logind.PrepareForSleep(true);
        QTRY_COMPARE(about.size(), 1);
        QCOMPARE(logind.open(u"delay"_s), 1);
        monitor.releaseSleepDelay();
        QTRY_COMPARE(logind.open(u"delay"_s), 0);

        Q_EMIT logind.PrepareForSleep(false);
        QTRY_COMPARE(resumed.size(), 1);
        QTRY_COMPARE(logind.open(u"delay"_s), 1);

        // Failsafe: the delay is released even if nobody calls releaseSleepDelay().
        monitor.setMaxDelayMs(200);
        Q_EMIT logind.PrepareForSleep(true);
        QTRY_COMPARE(about.size(), 2);
        QCOMPARE(logind.open(u"delay"_s), 1);
        QTRY_COMPARE_WITH_TIMEOUT(logind.open(u"delay"_s), 0, 2000);
        Q_EMIT logind.PrepareForSleep(false);
        QTRY_COMPARE(logind.open(u"delay"_s), 1);
        QTRY_COMPARE(resumed.size(), 2);

        // Signals that queued up while the process was frozen are reported by their outcome: awake after sleeping.
        for (bool start : {true, false, true, false}) {
            Q_EMIT logind.PrepareForSleep(start);
        }
        QTRY_COMPARE(resumed.size(), 3);
        QTest::qWait(150);
        QCOMPARE(about.size(), 2);
        QCOMPARE(resumed.size(), 3);
        // About to sleep.
        for (bool start : {true, false, true}) {
            Q_EMIT logind.PrepareForSleep(start);
        }
        QTRY_COMPARE(about.size(), 3);
        QTest::qWait(150);
        QCOMPARE(resumed.size(), 3);
        // Already asleep: waking and going back to sleep in one go needs no preparation, the delay is released.
        QTRY_COMPARE(logind.open(u"delay"_s), 0);
        for (bool start : {false, true}) {
            Q_EMIT logind.PrepareForSleep(start);
        }
        QTest::qWait(150);
        QCOMPARE(about.size(), 3);
        QCOMPARE(resumed.size(), 3);
        QTRY_COMPARE(logind.open(u"delay"_s), 0);
        Q_EMIT logind.PrepareForSleep(false);
        QTRY_COMPARE(resumed.size(), 4);
        QTRY_COMPARE(logind.open(u"delay"_s), 1);

        // Block inhibitors live as long as the blocker.
        {
            auto blocker = monitor.blockSleep(u"Fetching messages"_s);
            QTRY_COMPARE(logind.open(u"block"_s), 1);
            QCOMPARE(logind.held.last().why, u"Fetching messages"_s);
        }
        QTRY_COMPARE(logind.open(u"block"_s), 0);

        // A blocker released before logind answered does not leak the inhibitor.
        monitor.blockSleep(u"short"_s).reset();
        QTest::qWait(100);
        QTRY_COMPARE(logind.open(u"block"_s), 0);

        bus.unregisterService(u"org.freedesktop.login1"_s);
        QTRY_VERIFY(!monitor.isAvailable());
        QCOMPARE(logind.open(u"delay"_s), 0);
        bus.unregisterObject(u"/org/freedesktop/login1"_s);
    }

    void sleepMonitorWithoutLogind()
    {
        SleepMonitor monitor(QDBusConnection::sessionBus());
        QVERIFY(!monitor.isAvailable());
        auto blocker = monitor.blockSleep(u"x"_s);
        QVERIFY(blocker);
        monitor.releaseSleepDelay();
    }

    // ---- Notifier ----

    void notifier()
    {
        FakeNotifications server;
        QDBusConnection bus = fakeBus();
        QVERIFY(bus.registerObject(u"/org/freedesktop/Notifications"_s, &server, QDBusConnection::ExportScriptableContents));
        QVERIFY(bus.registerService(u"org.freedesktop.Notifications"_s));

        QStringList log;
        FakeCore core(&log);
        core.queryReply = QJsonObject{{u"id"_s, 2}, {u"ts"_s, 1234}};
        auto notifier = std::make_unique<Notifier>(&core);
        notifier->setPreview(Settings::Preview::Full);
        QSignalSpy open(notifier.get(), &Notifier::openThread);
        QSignalSpy replyRequested(notifier.get(), &Notifier::replyRequested);

        auto notify = [&](const QString &thread, qint64 id, const QString &sender, const QString &body, const QString &title) {
            core.emitEvent(u"notify"_s,
                           QJsonObject{{u"thread"_s, thread},
                                       {u"message_id"_s, id},
                                       {u"title"_s, title},
                                       {u"body"_s, body},
                                       {u"author"_s, thread.mid(2)},
                                       {u"sender_name"_s, sender},
                                       {u"avatar"_s, QString()}});
        };

        notify(u"c:alice"_s, 1, u"Alice"_s, u"Hi"_s, u"Alice"_s);
        QTRY_COMPARE(server.shown.size(), 1);
        uint alice = server.shown[0].id;
        QCOMPARE(server.shown[0].summary, u"Alice"_s);
        QVERIFY(server.shown[0].hints.value(u"resident"_s).toBool());
        QCOMPARE(server.shown[0].timeout, -1);
        QCOMPARE(server.shown[0].body, u"Hi"_s);
        QVERIFY(!server.actionId(alice, u"Mark as Read"_s).isEmpty());
        QVERIFY(!server.actionId(alice, u"Reply"_s).isEmpty());
        QVERIFY(!server.shown[0].actions.contains(u"inline-reply"_s));

        // Same chat: a new notification takes the place of the old one, which is closed (no stacking).
        notify(u"c:alice"_s, 2, u"Alice"_s, u"How are you?"_s, u"Alice"_s);
        QTRY_COMPARE(server.shown.size(), 2);
        QCOMPARE(server.closed, QList<uint>{alice});
        QCOMPARE(server.shown[1].replaces, 0u);
        QCOMPARE(server.shown[1].summary, u"Alice (2)"_s);
        QCOMPARE(server.shown[1].body, u"Hi\nHow are you?"_s);
        QCOMPARE(server.shown[0].hints.value(u"x-kde-public-summary"_s).toString(), u"New message"_s);
        QCOMPARE(server.shown[1].hints.value(u"x-kde-public-summary"_s).toString(), u"2 new messages"_s);
        alice = server.shown[1].id;

        notify(u"g:friends"_s, 3, u"Bob"_s, u"Yo"_s, u"Friends"_s);
        QTRY_COMPARE(server.shown.size(), 3);
        const uint friends = server.shown[2].id;
        QVERIFY(friends != alice);
        QCOMPARE(server.shown[2].body, u"Bob: Yo"_s);
        QCOMPARE(notifier->activeThreads(), (QStringList{u"c:alice"_s, u"g:friends"_s}));

        // Read on another device.
        core.emitEvent(u"notify_clear"_s, QJsonObject{{u"thread"_s, u"g:friends"_s}});
        QTRY_VERIFY(server.closed.contains(friends));
        QCOMPARE(notifier->activeThreads(), QStringList{u"c:alice"_s});

        // "Mark as Read" sends a read receipt up to the newest message and withdraws the notification.
        server.invoke(alice, server.actionId(alice, u"Mark as Read"_s));
        QTRY_VERIFY(server.closed.contains(alice));
        QCOMPARE(core.queries.last().value("q"_L1).toString(), u"message"_s);
        QCOMPARE(core.queries.last().value("id"_L1).toInteger(), 2);
        QCOMPARE(core.commands.last().value("cmd"_L1).toString(), u"mark_read"_s);
        QCOMPARE(core.commands.last().value("up_to_ts"_L1).toInteger(), 1234);
        QVERIFY(notifier->activeThreads().isEmpty());

        // Click opens the chat with the activation token.
        notify(u"c:carol"_s, 4, u"Carol"_s, u"Hey"_s, u"Carol"_s);
        QTRY_COMPARE(server.shown.size(), 4);
        const uint carol = server.shown[3].id;
        server.invoke(carol, u"default"_s);
        QTRY_COMPARE(open.size(), 1);
        QCOMPARE(open[0][0].toString(), u"c:carol"_s);
        QCOMPARE(open[0][1].toString(), u"token-%1"_s.arg(carol));

        // Plain reply action opens the chat for typing.
        notify(u"c:dave"_s, 5, u"Dave"_s, u"?"_s, u"Dave"_s);
        QTRY_COMPARE(server.shown.size(), 5);
        const uint dave = server.shown[4].id;
        server.invoke(dave, server.actionId(dave, u"Reply"_s));
        QTRY_COMPARE(replyRequested.size(), 1);
        QCOMPARE(replyRequested[0][0].toString(), u"c:dave"_s);

        // Inline reply when enabled: sends the text and marks the chat read.
        notifier->setInlineReply(true);
        notify(u"c:erin"_s, 6, u"Erin"_s, u"ping"_s, u"Erin"_s);
        QTRY_COMPARE(server.shown.size(), 6);
        const uint erin = server.shown[5].id;
        QVERIFY(server.shown[5].actions.contains(u"inline-reply"_s));
        server.reply(erin, u"pong"_s);
        QTRY_VERIFY(server.closed.contains(erin));
        const auto sends = std::count_if(core.commands.cbegin(), core.commands.cend(), [](const QJsonObject &c) {
            return c.value("cmd"_L1).toString() == "send"_L1 && c.value("thread"_L1).toString() == "c:erin"_L1
                && c.value("body"_L1).toString() == "pong"_L1 && !c.value("local_id"_L1).toString().isEmpty();
        });
        QCOMPARE(sends, 1);
        QCOMPARE(core.commands.last().value("cmd"_L1).toString(), u"mark_read"_s);

        // The chat on screen is not notified.
        const auto before = server.shown.size();
        notifier->setActiveThread(u"c:frank"_s);
        notify(u"c:frank"_s, 7, u"Frank"_s, u"hi"_s, u"Frank"_s);
        QTest::qWait(100);
        QCOMPARE(server.shown.size(), before);

        // Hidden preview: one shared notification without names or text.
        notifier->setActiveThread(QString());
        notifier->setPreview(Settings::Preview::Hidden);
        // Messages in quick succession form one alert.
        notify(u"c:gina"_s, 8, u"Gina"_s, u"secret"_s, u"Gina"_s);
        notify(u"c:hank"_s, 9, u"Hank"_s, u"secret"_s, u"Hank"_s);
        QTRY_COMPARE(server.shown.size(), before + 1);
        QCOMPARE(server.shown.last().summary, u"Sigmo"_s);
        QCOMPARE(server.shown.last().body, u"2 new messages"_s);
        QVERIFY(server.actionId(server.shown.last().id, u"Reply"_s).isEmpty());

        notifier.reset();
        bus.unregisterService(u"org.freedesktop.Notifications"_s);
        bus.unregisterObject(u"/org/freedesktop/Notifications"_s);
    }

    // Hidden preview: the shared notification counts several chats; reading one chat elsewhere keeps the others,
    // "Mark as Read" reads every chat it counts.
    void notifierHiddenPreview()
    {
        FakeNotifications server;
        QDBusConnection bus = fakeBus();
        QVERIFY(bus.registerObject(u"/org/freedesktop/Notifications"_s, &server, QDBusConnection::ExportScriptableContents));
        QVERIFY(bus.registerService(u"org.freedesktop.Notifications"_s));

        QStringList log;
        FakeCore core(&log);
        core.queryReply = QJsonObject{{u"ts"_s, 1000}};
        Notifier notifier(&core);
        notifier.setPreview(Settings::Preview::Hidden);
        auto notify = [&](const QString &thread, qint64 id) {
            core.emitEvent(u"notify"_s,
                           QJsonObject{{u"thread"_s, thread}, {u"message_id"_s, id}, {u"title"_s, thread}, {u"body"_s, u"secret"_s}});
        };

        notify(u"c:a"_s, 1);
        QTRY_COMPARE(server.shown.size(), 1);
        notify(u"c:a"_s, 2);
        QTRY_COMPARE(server.shown.last().body, u"2 new messages"_s);
        notify(u"c:a"_s, 3);
        QTRY_COMPARE(server.shown.last().body, u"3 new messages"_s);
        notify(u"c:b"_s, 4);
        QTRY_COMPARE(server.shown.last().body, u"4 new messages"_s);
        uint shared = server.shown.last().id;
        QCOMPARE(server.closed.size(), 3);
        QCOMPARE(notifier.activeThreads(), QStringList{u"*"_s});

        // Chat b read on another device: the notification stays for a with its count, changed silently and
        // without a timeout, so that the server does not expire it after the replacement.
        server.popupClosed(shared);
        core.emitEvent(u"notify_clear"_s, QJsonObject{{u"thread"_s, u"c:b"_s}});
        QTRY_COMPARE(server.shown.last().body, u"3 new messages"_s);
        QCOMPARE(server.shown.last().replaces, shared);
        QCOMPARE(server.shown.last().timeout, 0);
        QCOMPARE(server.shown.last().hints.value(u"x-kde-public-summary"_s).toString(), u"3 new messages"_s);
        QVERIFY(server.shown.last().hints.value(u"x-kde-silent-update"_s).toBool());
        server.expiryTimer(shared);
        QTest::qWait(50);
        QVERIFY(!server.closed.contains(shared));
        QCOMPARE(notifier.activeThreads(), QStringList{u"*"_s});
        // A chat that is not counted changes nothing.
        const auto shownBefore = server.shown.size();
        core.emitEvent(u"notify_clear"_s, QJsonObject{{u"thread"_s, u"c:zzz"_s}});
        QTest::qWait(100);
        QCOMPARE(server.shown.size(), shownBefore);

        // "Mark as Read" reads every counted chat up to its newest message.
        notify(u"c:b"_s, 5);
        QTRY_COMPARE(server.shown.last().body, u"4 new messages"_s);
        QVERIFY(server.closed.contains(shared));
        shared = server.shown.last().id;
        core.commands.clear();
        core.queries.clear();
        server.invoke(shared, server.actionId(shared, u"Mark as Read"_s));
        QTRY_VERIFY(server.closed.contains(shared));
        QStringList read;
        for (const QJsonObject &c : std::as_const(core.commands)) {
            QCOMPARE(c.value("cmd"_L1).toString(), u"mark_read"_s);
            QCOMPARE(c.value("up_to_ts"_L1).toInteger(), 1000);
            read.append(c.value("thread"_L1).toString());
        }
        read.sort();
        QCOMPARE(read, (QStringList{u"c:a"_s, u"c:b"_s}));
        QList<qint64> asked;
        for (const QJsonObject &q : std::as_const(core.queries)) {
            asked.append(q.value("id"_L1).toInteger());
        }
        std::sort(asked.begin(), asked.end());
        QCOMPARE(asked, (QList<qint64>{3, 5}));
        QVERIFY(notifier.activeThreads().isEmpty());

        bus.unregisterService(u"org.freedesktop.Notifications"_s);
        bus.unregisterObject(u"/org/freedesktop/Notifications"_s);
    }

    // Quitting withdraws nothing whose reason is still there (unread messages, a missed call, a failure); a tap then
    // starts Sigmo. What only the running program can keep true goes: a ringing call, a group call to join.
    void notifierLeavesNotificationsBehind()
    {
        FakeNotifications server;
        QDBusConnection bus = fakeBus();
        QGuiApplication::setDesktopFileName(u"org.sigmo.Sigmo"_s);
        QVERIFY(bus.registerObject(u"/org/freedesktop/Notifications"_s, &server, QDBusConnection::ExportScriptableContents));
        QVERIFY(bus.registerService(u"org.freedesktop.Notifications"_s));

        QStringList log;
        FakeCore core(&log);
        core.queryReplies.insert(u"thread"_s, QJsonObject{{u"title"_s, u"Mia"_s}});
        auto notifier = std::make_unique<Notifier>(&core);
        const auto idOf = [&server](const QString &summary) {
            const auto it = std::ranges::find(server.shown, summary, &FakeNotifications::Shown::summary);
            return it == server.shown.end() ? 0u : it->id;
        };
        const auto call = [&core](const QString &id, const QString &state, const QString &reason = {}) {
            core.emitEvent(u"call_state"_s, QJsonObject{{u"call_id"_s, id}, {u"thread"_s, u"c:mia"_s}, {u"direction"_s, u"incoming"_s},
                                                        {u"state"_s, state}, {u"reason"_s, reason}, {u"connected_at"_s, 0}});
        };
        core.emitEvent(u"notify"_s, QJsonObject{{u"thread"_s, u"c:mia"_s}, {u"message_id"_s, 1}, {u"title"_s, u"Mia"_s}, {u"body"_s, u"Hi"_s}});
        call(u"1"_s, u"ended"_s, u"missed"_s);
        notifier->showFailure(u"Message not sent"_s, u"Open Sigmo"_s);
        notifier->showProblem(u"Sigmo cannot receive messages"_s, u"No longer linked"_s);
        core.emitEvent(u"notify"_s, QJsonObject{{u"thread"_s, u"g:family"_s}, {u"message_id"_s, 2}, {u"title"_s, u"Family"_s},
                                                {u"kind"_s, u"group_call"_s}, {u"author"_s, u"mia"_s}, {u"sender_name"_s, u"Mia"_s}});
        call(u"2"_s, u"incoming"_s);
        QTRY_COMPARE(server.shown.size(), 6);
        for (const auto &shown : std::as_const(server.shown)) {
            QCOMPARE(shown.hints.value(u"desktop-entry"_s).toString(), u"org.sigmo.Sigmo"_s);
            QVERIFY(shown.actions.contains(u"default"_s));
            // The lock screen learns neither names nor text.
            const QString summary = shown.hints.value(u"x-kde-public-summary"_s).toString();
            QVERIFY2(!summary.isEmpty(), qPrintable(shown.summary));
            QVERIFY2(!summary.contains(u"Mia"_s) && !summary.contains(u"Hi"_s), qPrintable(summary));
        }
        // Let the answers to Notify arrive: without an id nothing could be closed.
        QTest::qWait(100);
        notifier.reset();
        QCoreApplication::sendPostedEvents(nullptr, QEvent::DeferredDelete);
        QTest::qWait(300);
        const QSet<uint> closed(server.closed.cbegin(), server.closed.cend());
        QCOMPARE(closed, (QSet<uint>{idOf(u"Incoming call"_s), idOf(u"Mia started a group call"_s)}));

        bus.unregisterService(u"org.freedesktop.Notifications"_s);
        bus.unregisterObject(u"/org/freedesktop/Notifications"_s);
    }

    // Signed out: no chat is left that a notification could open. A device that was only unlinked keeps its chats and
    // with them the notifications. What keeps Sigmo from working is not the notifier's to withdraw.
    void notifierSignedOut()
    {
        FakeNotifications server;
        QDBusConnection bus = fakeBus();
        QVERIFY(bus.registerObject(u"/org/freedesktop/Notifications"_s, &server, QDBusConnection::ExportScriptableContents));
        QVERIFY(bus.registerService(u"org.freedesktop.Notifications"_s));

        QStringList log;
        FakeCore core(&log);
        Notifier notifier(&core);
        core.emitEvent(u"notify"_s, QJsonObject{{u"thread"_s, u"c:mia"_s}, {u"message_id"_s, 1}, {u"title"_s, u"Mia"_s}, {u"body"_s, u"Hi"_s}});
        core.emitEvent(u"call_state"_s, QJsonObject{{u"call_id"_s, u"1"_s}, {u"thread"_s, u"c:mia"_s}, {u"direction"_s, u"incoming"_s},
                                                    {u"state"_s, u"ended"_s}, {u"reason"_s, u"missed"_s}, {u"connected_at"_s, 0}});
        notifier.showFailure(u"Message not sent"_s, u"Open Sigmo"_s, u"c:mia"_s);
        notifier.showProblem(u"Sigmo cannot receive messages"_s, u"No longer linked"_s);
        QTRY_COMPARE(server.shown.size(), 4);
        const auto problem = std::ranges::find(server.shown, u"Sigmo cannot receive messages"_s, &FakeNotifications::Shown::summary)->id;
        QTest::qWait(100);

        core.emitEvent(u"account_state"_s, QJsonObject{{u"state"_s, u"unlinked"_s}});
        QTest::qWait(200);
        QVERIFY(server.closed.isEmpty());
        core.emitEvent(u"account_state"_s, QJsonObject{{u"state"_s, u"unregistered"_s}});
        QTRY_COMPARE(QSet<uint>(server.closed.cbegin(), server.closed.cend()).size(), 3);
        QTest::qWait(100);
        QVERIFY(!server.closed.contains(problem));
        QVERIFY(notifier.activeThreads().isEmpty());

        bus.unregisterService(u"org.freedesktop.Notifications"_s);
        bus.unregisterObject(u"/org/freedesktop/Notifications"_s);
    }

    // After the popup has closed the notification stays usable in the drawer: a tap opens the chat, reading
    // elsewhere withdraws it, a new message in the chat brings a new notification with a popup.
    void notifierInDrawer()
    {
        FakeNotifications server;
        QDBusConnection bus = fakeBus();
        QVERIFY(bus.registerObject(u"/org/freedesktop/Notifications"_s, &server, QDBusConnection::ExportScriptableContents));
        QVERIFY(bus.registerService(u"org.freedesktop.Notifications"_s));

        QStringList log;
        FakeCore core(&log);
        Notifier notifier(&core);
        notifier.setPreview(Settings::Preview::Full);
        QSignalSpy open(&notifier, &Notifier::openThread);
        auto notify = [&](const QString &thread, qint64 id, const QString &body) {
            core.emitEvent(u"notify"_s, QJsonObject{{u"thread"_s, thread}, {u"message_id"_s, id}, {u"title"_s, thread}, {u"body"_s, body}});
        };

        notify(u"c:a"_s, 1, u"one"_s);
        QTRY_COMPARE(server.shown.size(), 1);
        const uint a = server.shown[0].id;
        server.popupClosed(a);
        QTest::qWait(50);
        QCOMPARE(notifier.activeThreads(), QStringList{u"c:a"_s});
        server.invoke(a, u"default"_s);
        QTRY_COMPARE(open.size(), 1);
        QCOMPARE(open[0][0].toString(), u"c:a"_s);
        QTRY_VERIFY(server.closed.contains(a));

        notify(u"c:b"_s, 2, u"two"_s);
        QTRY_COMPARE(server.shown.size(), 2);
        const uint b = server.shown[1].id;
        server.popupClosed(b);
        core.emitEvent(u"notify_clear"_s, QJsonObject{{u"thread"_s, u"c:b"_s}});
        QTRY_VERIFY(server.closed.contains(b));

        notify(u"c:c"_s, 3, u"three"_s);
        QTRY_COMPARE(server.shown.size(), 3);
        const uint c = server.shown[2].id;
        server.popupClosed(c);
        notify(u"c:c"_s, 4, u"four"_s);
        QTRY_COMPARE(server.shown.size(), 4);
        QVERIFY(server.closed.contains(c));
        QCOMPARE(server.shown[3].replaces, 0u);
        QCOMPARE(server.shown[3].body, u"three\nfour"_s);
        const uint c2 = server.shown[3].id;
        QVERIFY(!server.actionId(c2, u"Mark as Read"_s).isEmpty());
        server.invoke(c2, server.actionId(c2, u"Mark as Read"_s));
        QTRY_VERIFY(server.closed.contains(c2));
        QVERIFY(notifier.activeThreads().isEmpty());

        // A slow server: the next message comes before the server has answered for the first one. The first
        // notification is still closed once the server knows it.
        server.holdReplies = true;
        notify(u"c:d"_s, 5, u"five"_s);
        QTRY_COMPARE(server.shown.size(), 5);
        const uint d = server.shown[4].id;
        notify(u"c:d"_s, 6, u"six"_s);
        QTRY_COMPARE(server.shown.size(), 6);
        QVERIFY(!server.closed.contains(d));
        server.releaseReplies();
        QTRY_VERIFY(server.closed.contains(d));
        QVERIFY(!server.closed.contains(server.shown[5].id));

        bus.unregisterService(u"org.freedesktop.Notifications"_s);
        bus.unregisterObject(u"/org/freedesktop/Notifications"_s);
    }

    // A call ringing here: a critical "call.incoming" notification with Accept and Decline and no timeout, also for
    // the chat on screen and with message notifications off; it goes once the call stops ringing. A call that rang
    // unanswered leaves a missed call notification with "Call back" (a message notification: not while those are off
    // or the chat is on screen), withdrawn with the chat.
    void notifierCall()
    {
        FakeNotifications server;
        QDBusConnection bus = fakeBus();
        QVERIFY(bus.registerObject(u"/org/freedesktop/Notifications"_s, &server, QDBusConnection::ExportScriptableContents));
        QVERIFY(bus.registerService(u"org.freedesktop.Notifications"_s));

        QStringList log;
        FakeCore core(&log);
        Notifier notifier(&core);
        QSignalSpy accept(&notifier, &Notifier::acceptCallRequested);
        QSignalSpy decline(&notifier, &Notifier::declineCallRequested);
        QSignalSpy callBack(&notifier, &Notifier::callBackRequested);
        notifier.setEnabled(false);
        notifier.setActiveThread(u"c:caller"_s);
        const auto call = [&core](const QString &id, const QString &state, const QString &reason = {}, qint64 connectedAt = 0) {
            core.emitEvent(u"call_state"_s, QJsonObject{{u"call_id"_s, id}, {u"thread"_s, u"c:caller"_s}, {u"direction"_s, u"incoming"_s},
                                                        {u"video"_s, true}, {u"state"_s, state}, {u"reason"_s, reason},
                                                        {u"connected_at"_s, connectedAt}});
        };

        // Answered from the notification.
        call(u"1"_s, u"incoming"_s);
        call(u"1"_s, u"incoming"_s);
        QTRY_COMPARE(server.shown.size(), 1);
        const uint ring = server.shown[0].id;
        QCOMPARE(server.shown[0].summary, u"Incoming video call"_s);
        QCOMPARE(server.shown[0].hints.value(u"category"_s).toString(), u"call.incoming"_s);
        QCOMPARE(server.shown[0].hints.value(u"urgency"_s).toInt(), 2);
        QCOMPARE(server.shown[0].timeout, 0);
        QCOMPARE(server.shown[0].hints.value(u"x-kde-public-summary"_s).toString(), u"Incoming video call"_s);
        server.invoke(ring, server.actionId(ring, u"Accept"_s));
        QTRY_COMPARE(accept.size(), 1);
        QCOMPARE(accept[0][0].toString(), u"1"_s);
        QVERIFY(accept[0][1].toBool());
        QCOMPARE(accept[0][2].toString(), u"token-%1"_s.arg(ring));
        call(u"1"_s, u"connecting"_s);
        QTRY_VERIFY(server.closed.contains(ring));
        call(u"1"_s, u"ended"_s, u"hangup_remote"_s, 1000);

        // Declined from the notification: nothing missed.
        call(u"2"_s, u"incoming"_s);
        QTRY_COMPARE(server.shown.size(), 2);
        const uint ring2 = server.shown[1].id;
        server.invoke(ring2, server.actionId(ring2, u"Decline"_s));
        QTRY_COMPARE(decline.size(), 1);
        QCOMPARE(decline[0][0].toString(), u"2"_s);
        call(u"2"_s, u"ended"_s, u"declined_local"_s);
        QTRY_VERIFY(server.closed.contains(ring2));

        // Answered on another device: nothing missed.
        call(u"3"_s, u"incoming"_s);
        QTRY_COMPARE(server.shown.size(), 3);
        call(u"3"_s, u"ended"_s, u"accepted_elsewhere"_s);
        QTRY_VERIFY(server.closed.contains(server.shown[2].id));

        // Missed calls are message notifications: none while those are off or the chat is on screen.
        call(u"4"_s, u"incoming"_s);
        QTRY_COMPARE(server.shown.size(), 4);
        call(u"4"_s, u"ended"_s, u"hangup_remote"_s);
        QTRY_VERIFY(server.closed.contains(server.shown[3].id));
        notifier.setEnabled(true);
        call(u"5"_s, u"incoming"_s);
        QTRY_COMPARE(server.shown.size(), 5);
        call(u"5"_s, u"ended"_s, u"missed"_s);
        QTRY_VERIFY(server.closed.contains(server.shown[4].id));
        QTest::qWait(100);
        QCOMPARE(server.shown.size(), 5);

        // The caller gave up: a missed call with "Call back".
        notifier.setActiveThread(u"c:other"_s);
        call(u"6"_s, u"incoming"_s);
        QTRY_COMPARE(server.shown.size(), 6);
        call(u"6"_s, u"ended"_s, u"hangup_remote"_s);
        QTRY_COMPARE(server.shown.size(), 7);
        const uint missed = server.shown[6].id;
        QCOMPARE(server.shown[6].summary, u"Missed video call"_s);
        QCOMPARE(server.shown[6].hints.value(u"x-kde-public-summary"_s).toString(), u"Missed video call"_s);
        server.invoke(missed, server.actionId(missed, u"Call back"_s));
        QTRY_COMPARE(callBack.size(), 1);
        QCOMPARE(callBack[0][0].toString(), u"c:caller"_s);
        QVERIFY(callBack[0][1].toBool());
        QTRY_VERIFY(server.closed.contains(missed));

        // Nobody answered; reading the chat withdraws the missed call.
        call(u"7"_s, u"incoming"_s);
        call(u"7"_s, u"ended"_s, u"missed"_s);
        QTRY_COMPARE(server.shown.size(), 9);
        notifier.clearThread(u"c:caller"_s);
        QTRY_VERIFY(server.closed.contains(server.shown[8].id));
        QCOMPARE(server.shown.size(), 9);

        // A group call rings (who lets it ring is named when the contacts know them); missed, it says so.
        const QString group = u"g:"_s + QString(64, u'a');
        const auto groupCall = [&core, &group](const QString &state, const QString &reason = {}) {
            core.emitEvent(u"call_state"_s, QJsonObject{{u"call_id"_s, u"8"_s}, {u"thread"_s, group}, {u"direction"_s, u"incoming"_s},
                                                        {u"video"_s, false}, {u"state"_s, state}, {u"reason"_s, reason},
                                                        {u"group"_s, true}, {u"ringer"_s, u"aci-ringer"_s}, {u"connected_at"_s, 0}});
        };
        groupCall(u"incoming"_s);
        QTRY_COMPARE(server.shown.size(), 10);
        QCOMPARE(server.shown[9].summary, u"Incoming group call"_s);
        groupCall(u"ended"_s, u"missed"_s);
        QTRY_COMPARE(server.shown.size(), 11);
        QCOMPARE(server.shown[10].summary, u"Missed group call"_s);

        // Someone else started a group call that does not ring here: "Join" calls in the group, replacing the
        // chat's earlier call notification.
        core.emitEvent(u"notify"_s, QJsonObject{{u"thread"_s, group}, {u"message_id"_s, 42}, {u"title"_s, u"Family"_s},
                                                {u"body"_s, QString()}, {u"kind"_s, u"group_call"_s}, {u"author"_s, u"aci-mia"_s},
                                                {u"sender_name"_s, u"Mia"_s}});
        QTRY_COMPARE(server.shown.size(), 12);
        QTRY_VERIFY(server.closed.contains(server.shown[10].id));
        const uint started = server.shown[11].id;
        QCOMPARE(server.shown[11].summary, u"Mia started a group call"_s);
        QCOMPARE(server.shown[11].hints.value(u"x-kde-public-summary"_s).toString(), u"A group call started"_s);
        server.invoke(started, server.actionId(started, u"Join"_s));
        QTRY_COMPARE(callBack.size(), 2);
        QCOMPARE(callBack[1][0].toString(), group);
        QVERIFY(!callBack[1][1].toBool());
        QTRY_VERIFY(server.closed.contains(started));

        // Swiped away while it rings: the same call does not ring again (a group call reports every change of who
        // is in it as "incoming" again).
        call(u"9"_s, u"incoming"_s);
        QTRY_COMPARE(server.shown.size(), 13);
        Q_EMIT server.NotificationClosed(server.shown[12].id, 2);
        QTest::qWait(50);
        call(u"9"_s, u"incoming"_s);
        QTest::qWait(200);
        QCOMPARE(server.shown.size(), 13);
        call(u"9"_s, u"ended"_s, u"accepted_elsewhere"_s);

        // Declined or busy on another device of ours: the ringing goes, nothing is missed here (the chat is not on
        // screen, a missed call would show). Also when the call ends before the server has shown the ringing one.
        for (const QString &reason : {u"declined_elsewhere"_s, u"busy_elsewhere"_s, u"accepted_elsewhere"_s}) {
            const int before = server.shown.size();
            call(reason, u"incoming"_s);
            call(reason, u"ended"_s, reason);
            QTRY_COMPARE(server.shown.size(), before + 1);
            QTRY_VERIFY(server.closed.contains(server.shown[before].id));
            QTest::qWait(100);
            QCOMPARE(server.shown.size(), before + 1);
        }

        bus.unregisterService(u"org.freedesktop.Notifications"_s);
        bus.unregisterObject(u"/org/freedesktop/Notifications"_s);
    }

    // A call keeps the system awake (logind block inhibitor) and, for video, the screen on (ScreenSaver.Inhibit).
    void callInhibitor()
    {
        FakeScreenSaver saver;
        QDBusConnection bus = fakeBus();
        QVERIFY(bus.registerObject(u"/ScreenSaver"_s, &saver, QDBusConnection::ExportScriptableContents));
        QVERIFY(bus.registerService(u"org.freedesktop.ScreenSaver"_s));

        QStringList log;
        FakeSleep sleep(&log);
        {
            CallInhibitor inhibitor(&sleep);
            inhibitor.setKeepAwake(true);
            inhibitor.setKeepAwake(true);
            QCOMPARE(sleep.activeBlockers, 1);
            inhibitor.setKeepScreenOn(true);
            QTRY_VERIFY(inhibitor.keepsScreenOn());
            QCOMPARE(saver.active.size(), 1);
            QCOMPARE(saver.reasons.last(), u"Video call"_s);
            inhibitor.setKeepScreenOn(false);
            QTRY_COMPARE(saver.active.size(), 0);
            QVERIFY(!inhibitor.keepsScreenOn());

            // Switched off before the answer came: released once it is there.
            inhibitor.setKeepScreenOn(true);
            inhibitor.setKeepScreenOn(false);
            QTRY_COMPARE(saver.reasons.size(), 2);
            QTRY_COMPARE(saver.active.size(), 0);
            QVERIFY(!inhibitor.keepsScreenOn());

            inhibitor.setKeepAwake(false);
            QCOMPARE(sleep.activeBlockers, 0);
            inhibitor.setKeepAwake(true);
            inhibitor.setKeepScreenOn(true);
            QTRY_COMPARE(saver.active.size(), 1);
        }
        // Gone with the call ended or Sigmo quitting.
        QCOMPARE(sleep.activeBlockers, 0);
        QTRY_COMPARE(saver.active.size(), 0);

        bus.unregisterService(u"org.freedesktop.ScreenSaver"_s);
        bus.unregisterObject(u"/ScreenSaver"_s);
    }

    // The device's orientation comes from the accelerometer, claimed only while needed; lying flat keeps the last one.
    void deviceOrientation()
    {
        FakeSensorProxy proxy;
        QDBusConnection bus = fakeBus();
        QVERIFY(bus.registerObject(u"/net/hadess/SensorProxy"_s, &proxy,
                                   QDBusConnection::ExportScriptableSlots | QDBusConnection::ExportScriptableProperties));
        QVERIFY(bus.registerService(u"net.hadess.SensorProxy"_s));

        DeviceOrientation orientation(QDBusConnection::sessionBus());
        QSignalSpy changed(&orientation, &DeviceOrientation::changed);
        QCOMPARE(orientation.degrees(), 0);
        proxy.current = u"left-up"_s;
        orientation.setActive(true);
        QTRY_COMPARE(proxy.claims, 1);
        QTRY_COMPARE(orientation.degrees(), 90);
        proxy.turn(u"bottom-up"_s);
        QTRY_COMPARE(orientation.degrees(), 180);
        proxy.turn(u"undefined"_s);
        proxy.turn(u"right-up"_s);
        QTRY_COMPARE(orientation.degrees(), 270);
        QCOMPARE(changed.size(), 3);
        orientation.setActive(false);
        QTRY_COMPARE(proxy.claims, 0);
        proxy.turn(u"normal"_s);
        QTest::qWait(100);
        QCOMPARE(orientation.degrees(), 270);

        bus.unregisterService(u"net.hadess.SensorProxy"_s);
        bus.unregisterObject(u"/net/hadess/SensorProxy"_s);
        QCOMPARE(DeviceOrientation::degreesOf(u"normal"_s), 0);
        QCOMPARE(DeviceOrientation::degreesOf(u"undefined"_s), -1);
    }

    // ---- TrayIndicator ----

    // A start-up problem in the background: one persistent notification whose click opens the window.
    void notifierProblem()
    {
        FakeNotifications server;
        QDBusConnection bus = fakeBus();
        QVERIFY(bus.registerObject(u"/org/freedesktop/Notifications"_s, &server, QDBusConnection::ExportScriptableContents));
        QVERIFY(bus.registerService(u"org.freedesktop.Notifications"_s));

        Notifier notifier(nullptr);
        QSignalSpy activated(&notifier, &Notifier::problemActivated);
        notifier.showProblem(u"Sigmo cannot start"_s, u"Tap to open Sigmo."_s);
        QTRY_COMPARE(server.shown.size(), 1);
        const uint id = server.shown[0].id;
        QCOMPARE(server.shown[0].summary, u"Sigmo cannot start"_s);
        // A second report replaces the first.
        notifier.showProblem(u"Sigmo cannot start"_s, u"Other reason"_s);
        QTRY_COMPARE(server.shown.size(), 2);
        QCOMPARE(server.shown[1].replaces, id);

        // The click closes the notification; a problem reported at that very moment gets one of its own.
        connect(&notifier, &Notifier::problemActivated, &notifier, [&notifier] {
            notifier.showProblem(u"Sigmo cannot start"_s, u"Again"_s);
        });
        server.invoke(id, u"default"_s);
        QTRY_COMPARE(activated.size(), 1);
        QCOMPARE(activated[0][0].toString(), u"token-%1"_s.arg(id));
        QTRY_COMPARE(server.shown.size(), 3);
        QCOMPARE(server.shown[2].replaces, 0u);
        const uint again = server.shown[2].id;
        // The same when the old problem was solved just before.
        QTest::qWait(100);
        notifier.clearProblem();
        notifier.showProblem(u"Sigmo cannot start"_s, u"Another problem"_s);
        QTRY_VERIFY(server.closed.contains(again));
        QTRY_COMPARE(server.shown.size(), 4);
        QCOMPARE(server.shown[3].replaces, 0u);
        QVERIFY(!server.closed.contains(server.shown[3].id));
        QVERIFY(bus.unregisterService(u"org.freedesktop.Notifications"_s));
        bus.unregisterObject(u"/org/freedesktop/Notifications"_s);
    }

    void trayProblem()
    {
        QStringList log;
        FakeCore core(&log);
        LauncherBadge badge(u"org.sigmo.Sigmo"_s, QDBusConnection::sessionBus());
        TrayIndicator tray(&core, &badge);
        tray.setProblem(u"Messages cannot be opened"_s);
        QCOMPARE(tray.item()->status(), KStatusNotifierItem::NeedsAttention);
        QCOMPARE(tray.item()->toolTipSubTitle(), u"Messages cannot be opened"_s);
        QVERIFY(!tray.item()->overlayIconName().isEmpty());
        // Unread counts do not hide the problem.
        tray.setUnreadCount(2);
        QCOMPARE(tray.item()->toolTipSubTitle(), u"Messages cannot be opened"_s);
        tray.setProblem({});
        QCOMPARE(tray.item()->toolTipSubTitle(), u"2 unread messages"_s);
        QVERIFY(tray.item()->overlayIconName().isEmpty());
        tray.setUnreadCount(0);
        QCOMPARE(tray.item()->status(), KStatusNotifierItem::Passive);
    }

    void trayIndicator()
    {
        QStringList log;
        FakeCore core(&log);
        LauncherBadge badge(u"org.sigmo.Sigmo"_s, QDBusConnection::sessionBus());
        TrayIndicator tray(&core, &badge);
        QCOMPARE(tray.item()->status(), KStatusNotifierItem::Passive);
        QCOMPARE(tray.item()->iconName(), u"sigmo-symbolic"_s);
        QCOMPARE(tray.item()->attentionIconName(), u"sigmo-unread-symbolic"_s);
        QVERIFY(!tray.item()->associatedWindow());

        core.emitEvent(u"unread_total"_s, QJsonObject{{u"count"_s, 4}});
        QCOMPARE(tray.unreadCount(), 4);
        QCOMPARE(tray.item()->status(), KStatusNotifierItem::NeedsAttention);
        QCOMPARE(tray.item()->toolTipSubTitle(), u"4 unread messages"_s);
        QCOMPARE(badge.count(), 4);

        // Activating keeps the attention state while unread messages remain.
        QSignalSpy activate(&tray, &TrayIndicator::activateRequested);
        tray.item()->activate(QPoint());
        QCOMPARE(activate.size(), 1);
        QCOMPARE(tray.item()->status(), KStatusNotifierItem::NeedsAttention);

        core.queryReply = QJsonArray{
            QJsonObject{{u"id"_s, u"c:a"_s}, {u"unread"_s, 1}, {u"last_ts"_s, 50}},
            QJsonObject{{u"id"_s, u"c:b"_s}, {u"unread"_s, 3}, {u"last_ts"_s, 10}},
            QJsonObject{{u"id"_s, u"c:c"_s}, {u"unread"_s, 3}, {u"last_ts"_s, 20}},
            QJsonObject{{u"id"_s, u"c:d"_s}, {u"unread"_s, 0}, {u"last_ts"_s, 99}},
        };
        QCOMPARE(tray.mostUnreadThread(), u"c:c"_s);

        tray.setUnreadCount(0);
        QCOMPARE(tray.item()->status(), KStatusNotifierItem::Passive);
        QCOMPARE(badge.count(), 0);
    }
};

QTEST_MAIN(TestPlatformDBus)
#include "test_platformdbus.moc"

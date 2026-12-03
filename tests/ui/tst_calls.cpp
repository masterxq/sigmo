// SPDX-License-Identifier: AGPL-3.0-or-later
// Calls on the real QML with the demo counterpart (a second call engine in the core whose microphone is a tone): it
// rings, the call page takes it by touch, back leaves the call running behind a bar, the bar leads back, mute and
// hang up; the other side hanging up and a missed call; calling from the chat header; a video call with generated
// camera pictures (SIGMO_CAMERA_SOURCE=test) and the counterpart's test picture; group calls on the demo SFU
// (joining the running one, a member's ring, starting one). Skipped in builds without calls.
#include "CallLogModel.h"
#include "CallParticipantModel.h"
#include "CallSession.h"
#include "SigmoApi.h"
#include "SigmoModels.h"
#include "demo/DemoSession.h"

#include <KLocalizedQmlContext>
#include <KLocalizedString>

#include <QPointingDevice>
#include <QQmlApplicationEngine>
#include <QQmlExtensionPlugin>
#include <QQuickItem>
#include <QQuickStyle>
#include <QQuickWindow>
#include <QSignalSpy>
#include <QStandardPaths>
#include <QTest>
#include <QVideoFrame>
#include <QVideoSink>

Q_IMPORT_QML_PLUGIN(org_sigmo_uiPlugin)

using namespace Qt::StringLiterals;

class TestCalls : public QObject
{
    Q_OBJECT

    DemoSession *session = nullptr;
    QQmlApplicationEngine *engine = nullptr;
    QQuickWindow *window = nullptr;
    QPointingDevice *touch = nullptr;
    CallSession *call = nullptr;
    QString mia;

    QObject *page(const char *property) const
    {
        return window->property(property).value<QObject *>();
    }
    QQuickItem *find(QObject *in, const QString &name) const
    {
        return in ? in->findChild<QQuickItem *>(name) : nullptr;
    }
    // Visible items of that name anywhere in the window (list delegates and header contents are not QObject
    // children of their page).
    static void collect(QQuickItem *item, const QString &name, QList<QQuickItem *> &out)
    {
        if (!item || !item->isVisible())
            return;
        if (item->objectName() == name)
            out.append(item);
        for (QQuickItem *child : item->childItems())
            collect(child, name, out);
    }
    QList<QQuickItem *> allShown(const QString &name) const
    {
        QList<QQuickItem *> items;
        collect(window->contentItem(), name, items);
        return items;
    }
    QQuickItem *shown(const QString &name) const
    {
        const QList<QQuickItem *> items = allShown(name);
        return items.isEmpty() ? nullptr : items.first();
    }
    void openThread(const QString &thread)
    {
        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, thread));
        QTest::qWait(800);
    }
    QQuickItem *callItem(const QString &name) const
    {
        return find(page("callPage"), name);
    }
    bool callPageShown() const
    {
        return window->property("callPageShown").toBool();
    }
    // The layers are not sliding in or out (a tap would land where the button is not yet).
    bool settled() const
    {
        auto *stack = window->property("pageStack").value<QObject *>();
        auto *layers = stack ? stack->property("layers").value<QObject *>() : nullptr;
        return layers && !layers->property("busy").toBool();
    }
    void tap(QQuickItem *i)
    {
        QVERIFY(i);
        QTRY_VERIFY(settled());
        QVERIFY(i->isVisible());
        const QPoint pt = i->mapToScene(QPointF(i->width() / 2, i->height() / 2)).toPoint();
        QTest::touchEvent(window, touch).press(0, pt, window);
        QTest::qWait(80);
        QTest::touchEvent(window, touch).release(0, pt, window);
        QTest::qWait(200);
    }
    // The demo person calls; false when this build has no calls.
    bool ring(bool video)
    {
        session->incomingCall(mia, video);
        return QTest::qWaitFor([this] { return call->state() == "incoming"_L1 || !call->available(); }, 5000)
            && call->state() == "incoming"_L1;
    }
    void waitEndedAndClosed()
    {
        QTRY_COMPARE_WITH_TIMEOUT(call->state(), u"ended"_s, 5000);
        // The page says how it ended, then closes.
        QTRY_VERIFY_WITH_TIMEOUT(!callPageShown(), 5000);
    }

private Q_SLOTS:
    void initTestCase()
    {
        if (qEnvironmentVariableIsEmpty("QT_QUICK_CONTROLS_STYLE"))
            QQuickStyle::setStyle(u"org.kde.breeze"_s);
        QCoreApplication::setOrganizationName(u"sigmo-test"_s);
        QCoreApplication::setApplicationName(u"tst_calls"_s);
        QStandardPaths::setTestModeEnabled(true);
        KLocalizedString::setApplicationDomain("sigmo");
        session = new DemoSession({}, this);
        session->setUpModels();
        call = SigmoModels::api()->call();
        touch = QTest::createTouchDevice();
        engine = new QQmlApplicationEngine(this);
        KLocalization::setupLocalizedContext(engine);
        engine->loadFromModule("org.sigmo.ui", "Main");
        QVERIFY(!engine->rootObjects().isEmpty());
        window = qobject_cast<QQuickWindow *>(engine->rootObjects().constFirst());
        QVERIFY(window);
        window->resize(415, 920);
        window->show();
        QVERIFY(QTest::qWaitForWindowExposed(window));
        QTest::qWait(300);
        mia = session->threadByTitle(u"Mia"_s);
        QVERIFY(!mia.isEmpty());
        if (!ring(false))
            QSKIP("this build cannot make calls (calls_unavailable)");
    }

    // It rings: the call page comes up with Decline and Accept; a tap takes the call.
    void acceptByTouch()
    {
        QTRY_VERIFY(callPageShown());
        QVERIFY(callItem(u"declineButton"_s)->isVisible());
        QVERIFY(!callItem(u"acceptAudioButton"_s)->isVisible());
        QVERIFY(!callItem(u"hangupButton"_s)->isVisible());
        QVERIFY(call->keepAwake());
        tap(callItem(u"acceptButton"_s));
        QTRY_COMPARE_WITH_TIMEOUT(call->state(), u"connected"_s, 5000);
        QVERIFY(call->connectedAt() > 0);
        QVERIFY(callItem(u"hangupButton"_s)->isVisible());
        QVERIFY(!callItem(u"declineButton"_s)->isVisible());
    }

    // Back leaves the page; the call goes on behind a bar over the chat list, which leads back.
    void backAndBar()
    {
        tap(callItem(u"callPageBack"_s));
        QTRY_VERIFY(!callPageShown());
        QCOMPARE(call->state(), u"connected"_s);
        QQuickItem *bar = find(page("chatListPage"), u"callBar"_s);
        QTRY_VERIFY(bar && bar->isVisible());
        tap(bar);
        QTRY_VERIFY(callPageShown());
        QVERIFY(!bar->isVisible());
    }

    void muteAndHangUp()
    {
        tap(callItem(u"micButton"_s));
        QTRY_VERIFY(!call->mic());
        QVERIFY(callItem(u"micButton"_s)->property("checked").toBool());
        tap(callItem(u"micButton"_s));
        QTRY_VERIFY(call->mic());
        // The button shows the call's state, also after a tap and a change made elsewhere.
        call->setMic(false);
        QTRY_VERIFY(callItem(u"micButton"_s)->property("checked").toBool());
        call->setMic(true);
        QTRY_VERIFY(!callItem(u"micButton"_s)->property("checked").toBool());
        tap(callItem(u"hangupButton"_s));
        waitEndedAndClosed();
        QCOMPARE(call->reason(), u"hangup_local"_s);
        QVERIFY(!call->keepAwake());
        // The call is in the log and in the chat.
        CallLogModel log;
        QVERIFY(log.rowCount() > 0);
        QCOMPARE(log.index(0).data(CallLogModel::ThreadIdRole).toString(), mia);
        QCOMPARE(log.index(0).data(CallLogModel::OutcomeRole).toString(), u"accepted"_s);
    }

    // The other side hangs up a running call; then a call that nobody takes is missed and offers to call back.
    void remoteEndsAndMissed()
    {
        QVERIFY(ring(false));
        call->accept(false);
        QTRY_COMPARE_WITH_TIMEOUT(call->state(), u"connected"_s, 5000);
        session->endCall();
        waitEndedAndClosed();
        QCOMPARE(call->reason(), u"hangup_remote"_s);

        QVERIFY(ring(false));
        session->endCall();
        waitEndedAndClosed();
        CallLogModel log;
        QCOMPARE(log.index(0).data(CallLogModel::OutcomeRole).toString(), u"missed"_s);
        openThread(mia);
        QTRY_VERIFY(shown(u"callBackButton"_s));
    }

    // The phone button of the chat calls; the demo person answers after ringing.
    void callFromChat()
    {
        QTRY_VERIFY(shown(u"callButton"_s));
        tap(shown(u"callButton"_s));
        QTRY_COMPARE_WITH_TIMEOUT(call->state(), u"ringing"_s, 5000);
        QVERIFY(!call->incoming());
        QTRY_VERIFY(callPageShown());
        QTRY_COMPARE_WITH_TIMEOUT(call->state(), u"connected"_s, 6000);
        tap(callItem(u"hangupButton"_s));
        waitEndedAndClosed();
    }

    // A video call with the generated cameras: the other side's test picture fills the page, the own picture shows,
    // the camera switches and turns off.
    void videoCall()
    {
        QCOMPARE(qEnvironmentVariable("SIGMO_CAMERA_SOURCE"), u"test"_s);
        QVERIFY(call->cameraAvailable());
        QCOMPARE(call->cameraCount(), 2);
        QVERIFY(ring(true));
        QVERIFY(callItem(u"acceptAudioButton"_s)->isVisible());
        tap(callItem(u"acceptButton"_s));
        QTRY_COMPARE_WITH_TIMEOUT(call->state(), u"connected"_s, 5000);
        QTRY_VERIFY(call->localVideo());
        QVERIFY(call->keepScreenOn());
        QVERIFY(call->localVideoSink());
        QTRY_VERIFY_WITH_TIMEOUT(call->localVideoSink()->videoFrame().isValid(), 5000);
        QTRY_VERIFY_WITH_TIMEOUT(call->remoteVideo(), 5000);
        QVERIFY(call->remoteVideoSink());
        QTRY_VERIFY_WITH_TIMEOUT(call->remoteVideoSink()->videoFrame().isValid(), 5000);
        // WebRTC starts small and scales with the bandwidth; the picture keeps its 4:3.
        const QSize remote = call->remoteVideoSink()->videoFrame().size();
        QCOMPARE(remote.width() * 3, remote.height() * 4);
        QVERIFY(callItem(u"remoteVideo"_s)->isVisible());
        QVERIFY(call->frontCamera());
        tap(callItem(u"switchCameraButton"_s));
        QTRY_VERIFY(!call->frontCamera());
        tap(callItem(u"cameraButton"_s));
        QTRY_VERIFY(!call->localVideo());
        QTRY_VERIFY(!call->localVideoSink()->videoFrame().isValid());
        call->hangup();
        waitEndedAndClosed();
        QVERIFY(!call->keepScreenOn());
    }

    // A call runs in the family group from the start: opening the group shows it above the messages and on its
    // call line; joining shows the two others as tiles, the speaker framed; leaving brings the bar back.
    void groupJoin()
    {
        const QString family = session->threadByTitle(u"Familie"_s);
        openThread(family);
        QTRY_VERIFY_WITH_TIMEOUT(shown(u"groupCallBar"_s), 5000);
        QTRY_VERIFY(shown(u"joinCallButton"_s));
        tap(shown(u"joinGroupCallButton"_s));
        QTRY_COMPARE_WITH_TIMEOUT(call->state(), u"connected"_s, 5000);
        QVERIFY(call->group());
        QTRY_VERIFY(callPageShown());
        QTRY_COMPARE_WITH_TIMEOUT(call->participants()->count(), 2, 5000);
        QCOMPARE(call->count(), 3);
        QTRY_COMPARE(allShown(u"callTile"_s).size(), 2);
        QVERIFY(callItem(u"callState"_s)->property("text").toString().contains(u"3 people"_s));
        // The demo members take turns speaking.
        QTRY_VERIFY_WITH_TIMEOUT(shown(u"speakingFrame"_s), 5000);
        tap(callItem(u"micButton"_s));
        QTRY_VERIFY(!call->mic());
        tap(callItem(u"hangupButton"_s));
        waitEndedAndClosed();
        QCOMPARE(call->reason(), u"hangup_local"_s);
        QTRY_VERIFY_WITH_TIMEOUT(shown(u"groupCallBar"_s), 10000);
    }

    // A member lets it ring in the hiking group: the page names them, a tap takes it; given up, it is missed.
    void groupRing()
    {
        const QString hike = session->threadByTitle(u"Wandergruppe"_s);
        session->groupCall(hike, true);
        QTRY_COMPARE_WITH_TIMEOUT(call->state(), u"incoming"_s, 5000);
        QVERIFY(call->group());
        QTRY_VERIFY(callPageShown());
        QVERIFY(callItem(u"callState"_s)->property("text").toString().contains(u"is calling the group"_s));
        tap(callItem(u"acceptButton"_s));
        QTRY_COMPARE_WITH_TIMEOUT(call->state(), u"connected"_s, 5000);
        QTRY_COMPARE_WITH_TIMEOUT(call->participants()->count(), 1, 5000);
        tap(callItem(u"hangupButton"_s));
        waitEndedAndClosed();
        session->endGroupCall(hike);

        session->groupCall(hike, true);
        QTRY_COMPARE_WITH_TIMEOUT(call->state(), u"incoming"_s, 5000);
        session->endGroupCall(hike);
        waitEndedAndClosed();
        QCOMPARE(call->reason(), u"missed"_s);
        CallLogModel log;
        QCOMPARE(log.index(0).data(CallLogModel::OutcomeRole).toString(), u"missed"_s);
        QVERIFY(log.index(0).data(CallLogModel::GroupRole).toBool());
    }

    // The phone button of a group starts a call that rings at the others; alone, the page waits, then a member
    // joins as a tile.
    void groupStartFromChat()
    {
        const QString group = session->threadByTitle(u"Balkonkraftwerk"_s);
        QVERIFY(!group.isEmpty());
        openThread(group);
        QTRY_VERIFY(shown(u"callButton"_s));
        tap(shown(u"callButton"_s));
        QTRY_VERIFY_WITH_TIMEOUT(call->active() && call->group(), 5000);
        QCOMPARE(call->thread(), group);
        QTRY_VERIFY(callPageShown());
        QTRY_COMPARE_WITH_TIMEOUT(call->state(), u"connected"_s, 5000);
        QTRY_VERIFY_WITH_TIMEOUT(call->participants()->count() > 0, 10000);
        QVERIFY(call->callId() != u"0"_s);
        QTRY_COMPARE(allShown(u"callTile"_s).size(), call->participants()->count());
        tap(callItem(u"hangupButton"_s));
        waitEndedAndClosed();
    }
};

QTEST_MAIN(TestCalls)
#include "tst_calls.moc"

// SPDX-License-Identifier: AGPL-3.0-or-later
// CallSession against a stand-in core: state from call_state and call_active, commands with the call id, a build
// without calls, the log model; CallVideo with frames from a foreign thread and the generated test cameras.
#include "CallLogModel.h"
#include "CallSession.h"
#include "CallVideo.h"
#include "CameraCapture.h"
#include "Fakes.h"
#include "SigmoApi.h"
#include "SigmoModels.h"
#include "platform/ContactDirectory.h"

#include <QJsonArray>
#include <QSignalSpy>
#include <QTest>
#include <QVideoFrame>
#include <QVideoSink>

#include <thread>

using namespace Qt::StringLiterals;

namespace
{
QJsonObject callState(const QString &state, const QString &direction = u"incoming"_s, const QString &reason = {})
{
    return QJsonObject{{u"call_id"_s, u"18446744073709551615"_s},
                       {u"thread"_s, u"c:peer"_s},
                       {u"direction"_s, direction},
                       {u"video"_s, true},
                       {u"state"_s, state},
                       {u"reason"_s, reason},
                       {u"mic"_s, true},
                       {u"local_video"_s, false},
                       {u"remote_video"_s, state == "connected"_L1},
                       {u"remote_audio"_s, true},
                       {u"connected_at"_s, state == "connected"_L1 ? 1000 : 0},
                       {u"relayed"_s, false}};
}
}

class TestCallSession : public QObject
{
    Q_OBJECT

    QStringList log;
    FakeCore *core = nullptr;
    SigmoApi *api = nullptr;

    QJsonObject lastCommand() const
    {
        return core->commands.isEmpty() ? QJsonObject() : core->commands.last();
    }
    void answer(bool ok, const QString &error = {})
    {
        const QJsonObject cmd = lastCommand();
        core->emitEvent(u"result"_s, QJsonObject{{u"id"_s, core->commands.size()}, {u"cmd"_s, cmd.value(u"cmd")},
                                                 {u"ok"_s, ok}, {u"error"_s, error}});
    }

private Q_SLOTS:
    void initTestCase()
    {
        core = new FakeCore(&log);
        core->setParent(this);
        auto *contacts = new ContactDirectory(core, nullptr, this);
        api = SigmoModels::initialize(core, contacts);
        QCOMPARE(api->call()->state(), QString());
        QVERIFY(!api->call()->active());
        QVERIFY(!api->call()->available());
        core->queryReplies.insert(u"calls_available"_s, true);

        // After a rebuild of the UI the running call comes from the core.
        core->queryReply = callState(u"ringing"_s, u"outgoing"_s);
        api->call()->refresh();
        QCOMPARE(api->call()->state(), u"ringing"_s);
        QVERIFY(!api->call()->incoming());
        // It ended while the core was restarted.
        core->queryReply = QJsonValue();
        api->call()->refresh();
        QCOMPARE(api->call()->state(), u"ended"_s);
        QCOMPARE(api->call()->reason(), u"failed"_s);
    }

    void followsTheCore()
    {
        CallSession *call = api->call();
        QSignalSpy changed(call, &CallSession::changed);
        core->emitEvent(u"call_state"_s, callState(u"incoming"_s));
        QCOMPARE(changed.size(), 1);
        QVERIFY(call->active());
        QVERIFY(call->incoming());
        QVERIFY(call->video());
        QVERIFY(call->keepAwake());
        QVERIFY(!call->keepScreenOn());
        QCOMPARE(call->stateText(), u"Incoming video call"_s);

        core->emitEvent(u"call_state"_s, callState(u"connected"_s));
        QVERIFY(call->remoteVideo());
        QCOMPARE(call->connectedAt(), 1000);
        QVERIFY(call->keepScreenOn());
        QVERIFY(call->stateText().isEmpty());

        core->emitEvent(u"call_state"_s, callState(u"ended"_s, u"incoming"_s, u"hangup_remote"_s));
        QVERIFY(!call->active());
        QVERIFY(!call->keepAwake());
        QVERIFY(!call->keepScreenOn());
        QCOMPARE(call->state(), u"ended"_s);
        QCOMPARE(call->stateText(), u"Call ended"_s);
    }

    void commandsCarryTheCallId()
    {
        CallSession *call = api->call();
        // Nothing to accept or end without a call.
        QCOMPARE(call->accept(false), -1);
        QCOMPARE(call->hangup(), -1);

        core->emitEvent(u"call_state"_s, callState(u"incoming"_s));
        // Without a camera a video call is taken without the own video.
        QVERIFY(call->accept(true) > 0);
        QCOMPARE(lastCommand().value(u"cmd").toString(), u"call_accept"_s);
        QCOMPARE(lastCommand().value(u"call_id").toString(), u"18446744073709551615"_s);
        QCOMPARE(lastCommand().value(u"video").toBool(), false);
        QCOMPARE(call->setLocalVideo(true), -1);

        QVERIFY(call->setMic(false) > 0);
        QCOMPARE(lastCommand().value(u"cmd").toString(), u"call_set"_s);
        QCOMPARE(lastCommand().value(u"mic").toBool(), false);
        QVERIFY(!lastCommand().contains(u"video"));

        // Starting another call leads to the running one.
        QSignalSpy show(call, &CallSession::showRequested);
        const int sent = int(core->commands.size());
        QCOMPARE(call->start(u"c:other"_s, false), -1);
        QCOMPARE(show.size(), 1);
        QCOMPARE(core->commands.size(), sent);

        QVERIFY(call->hangup() > 0);
        QCOMPARE(lastCommand().value(u"cmd").toString(), u"call_hangup"_s);
        core->emitEvent(u"call_state"_s, callState(u"ended"_s, u"incoming"_s, u"hangup_local"_s));

        QVERIFY(call->start(u"c:peer"_s, true) > 0);
        QCOMPARE(lastCommand().value(u"cmd").toString(), u"call_start"_s);
        QCOMPARE(lastCommand().value(u"thread").toString(), u"c:peer"_s);
        QVERIFY(lastCommand().value(u"video").toBool());

        QVERIFY(call->deleteLogEntries({u"1"_s, u"2"_s}) > 0);
        QCOMPARE(lastCommand().value(u"call_ids").toArray().size(), 2);
        QVERIFY(call->clearLog() > 0);
        QCOMPARE(lastCommand().value(u"cmd").toString(), u"call_log_clear"_s);
    }

    // The core says whether calls work (query calls_available); without them the buttons go away. A command that
    // still fails so tells the user why.
    void unavailable()
    {
        CallSession *call = api->call();
        QSignalSpy failed(api, &SigmoApi::commandFailed);
        QSignalSpy available(call, &CallSession::availableChanged);
        QVERIFY(call->available());
        core->queryReplies.insert(u"calls_available"_s, false);
        call->refresh();
        QVERIFY(!call->available());
        QCOMPARE(available.size(), 1);
        call->start(u"c:peer"_s, false);
        answer(false, u"calls_unavailable"_s);
        QCOMPARE(failed.size(), 1);
        QVERIFY(failed[0][3].toString().contains(u"cannot make calls"_s));
        core->queryReplies.insert(u"calls_available"_s, true);
        call->refresh();
        QVERIFY(call->available());
    }

    // The log follows new, changed and removed call messages; other messages stay out.
    void logModel()
    {
        core->queryReply = QJsonArray{
            QJsonObject{{u"id"_s, 2}, {u"thread"_s, u"c:a"_s}, {u"ts"_s, 2000}, {u"kind"_s, u"call"_s},
                        {u"call"_s, QJsonObject{{u"call_id"_s, u"22"_s}, {u"direction"_s, u"incoming"_s}, {u"outcome"_s, u"missed"_s}}}},
            QJsonObject{{u"id"_s, 1}, {u"thread"_s, u"c:b"_s}, {u"ts"_s, 1000}, {u"kind"_s, u"call"_s},
                        {u"call"_s, QJsonObject{{u"call_id"_s, u"11"_s}, {u"direction"_s, u"outgoing"_s}, {u"outcome"_s, u"accepted"_s},
                                                {u"duration_ms"_s, 65000}, {u"video"_s, true}}}},
        };
        CallLogModel model;
        core->queryReply = QJsonValue();
        QCOMPARE(model.rowCount(), 2);
        QVERIFY(model.index(0).data(CallLogModel::IncomingRole).toBool());
        QCOMPARE(model.index(1).data(CallLogModel::DurationRole).toLongLong(), 65000);
        QCOMPARE(model.callIds(), (QStringList{u"22"_s, u"11"_s}));

        const auto message = [](int id, qint64 ts, const QString &kind, const QString &outcome) {
            return QJsonObject{{u"message"_s, QJsonObject{{u"id"_s, id}, {u"thread"_s, u"c:a"_s}, {u"ts"_s, ts}, {u"kind"_s, kind},
                                                          {u"call"_s, QJsonObject{{u"call_id"_s, QString::number(id)}, {u"outcome"_s, outcome}}}}}};
        };
        core->emitEvent(u"message_new"_s, message(3, 3000, u"call"_s, u"unanswered"_s));
        core->emitEvent(u"message_new"_s, message(4, 4000, u"text"_s, {}));
        QCOMPARE(model.rowCount(), 3);
        QCOMPARE(model.index(0).data(CallLogModel::CallIdRole).toString(), u"3"_s);
        core->emitEvent(u"message_updated"_s, message(3, 3000, u"call"_s, u"accepted"_s));
        QCOMPARE(model.index(0).data(CallLogModel::OutcomeRole).toString(), u"accepted"_s);
        core->emitEvent(u"message_removed"_s, QJsonObject{{u"id"_s, 2}, {u"thread"_s, u"c:a"_s}});
        QCOMPARE(model.rowCount(), 2);
        QCOMPARE(model.callIds(), (QStringList{u"3"_s, u"11"_s}));
    }

    // Frames of the other side come from a thread of the call library and are drawn in the Qt thread.
    void remoteFrames()
    {
        CallVideo video;
        QVideoSink sink;
        video.setRemoteSink(&sink);
        // 4x2 packed I420: Y 8 bytes, U and V 2 bytes each.
        const QByteArray frame = QByteArray(8, char(200)) + QByteArray(2, char(90)) + QByteArray(2, char(240));
        std::thread library([&video, &frame] {
            video.deliverRemote(4, 2, reinterpret_cast<const uchar *>(frame.constData()), frame.size());
            // Too short for its size: dropped.
            video.deliverRemote(64, 64, reinterpret_cast<const uchar *>(frame.constData()), frame.size());
        });
        library.join();
        QTRY_VERIFY(sink.videoFrame().isValid());
        QVideoFrame shown = sink.videoFrame();
        QCOMPARE(shown.size(), QSize(4, 2));
        QVERIFY(shown.map(QVideoFrame::ReadOnly));
        QCOMPARE(shown.bits(0)[3], uchar(200));
        QCOMPARE(shown.bits(1)[1], uchar(90));
        QCOMPARE(shown.bits(2)[0], uchar(240));
        shown.unmap();
        video.clearRemote();
        QVERIFY(!sink.videoFrame().isValid());
    }

    // Sent frames are turned upright from the camera's mounting (libcamera, anticlockwise) and how the device is held
    // (clockwise); a front camera turns the other way. As Android's sensor orientation and device orientation.
    void frameRotation()
    {
        QCOMPARE(CameraCapture::frameRotation(0, false, 0), 0);
        QCOMPARE(CameraCapture::frameRotation(0, true, 90), 270);
        QCOMPARE(CameraCapture::frameRotation(0, false, 90), 90);
        // A phone camera mounted at 270 (Android sensor orientation 90), held upright and turned left side up.
        QCOMPARE(CameraCapture::frameRotation(270, false, 0), 90);
        QCOMPARE(CameraCapture::frameRotation(270, false, 90), 180);
        QCOMPARE(CameraCapture::frameRotation(90, true, 0), 270);
        QCOMPARE(CameraCapture::frameRotation(90, true, 90), 180);
        QCOMPARE(CameraCapture::frameRotation(90, true, 270), 0);
    }

    // The generated cameras (SIGMO_CAMERA_SOURCE=test) run through the same conversion as a real one.
    void testCameras()
    {
        qputenv("SIGMO_CAMERA_SOURCE", "test");
        CallVideo video;
        qputenv("SIGMO_CAMERA_SOURCE", "none");
        QVERIFY(video.cameraAvailable());
        QCOMPARE(video.cameraCount(), 2);
        QVERIFY(video.frontCamera());
        QVideoSink sink;
        video.setLocalSink(&sink);
        video.setCameraActive(true);
        QTRY_VERIFY_WITH_TIMEOUT(sink.videoFrame().isValid(), 5000);
        QCOMPARE(sink.videoFrame().size(), QSize(640, 480));
        QCOMPARE(sink.videoFrame().pixelFormat(), QVideoFrameFormat::Format_YUV420P);
        QSignalSpy changed(&video, &CallVideo::cameraChanged);
        video.switchCamera();
        QVERIFY(!video.frontCamera());
        QVERIFY(changed.size() > 0);
        sink.setVideoFrame(QVideoFrame());
        QTRY_VERIFY_WITH_TIMEOUT(sink.videoFrame().isValid(), 5000);
        video.setCameraActive(false);
        QVERIFY(!sink.videoFrame().isValid());
    }
};

QTEST_MAIN(TestCallSession)
#include "tst_callsession.moc"

// SPDX-License-Identifier: AGPL-3.0-or-later
// CallSession against a stand-in core: state from call_state and call_active, commands with the call id, a build
// without calls, the log model, group calls (participants, video sizes, peeks); CallVideo with frames from a foreign
// thread (also per device of a group call) and the generated test cameras.
#include "CallLogModel.h"
#include "CallParticipantModel.h"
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

QJsonObject participant(int demuxId, const QString &aci, bool video = false, qint64 speakerAt = 0)
{
    return QJsonObject{{u"demux_id"_s, demuxId}, {u"aci"_s, aci},        {u"audio"_s, true},       {u"video"_s, video},
                       {u"speaking"_s, false},   {u"presenting"_s, false}, {u"speaker_at"_s, speakerAt}, {u"added_at"_s, demuxId}};
}

QJsonObject groupState(const QString &callId, const QString &state, const QJsonArray &participants, const QString &reason = {})
{
    return QJsonObject{{u"call_id"_s, callId},
                       {u"thread"_s, u"g:group"_s},
                       {u"direction"_s, u"outgoing"_s},
                       {u"video"_s, false},
                       {u"state"_s, state},
                       {u"reason"_s, reason},
                       {u"mic"_s, true},
                       {u"local_video"_s, false},
                       {u"remote_video"_s, false},
                       {u"remote_audio"_s, false},
                       {u"connected_at"_s, state == "connected"_L1 ? 1000 : 0},
                       {u"relayed"_s, false},
                       {u"group"_s, true},
                       {u"ringer"_s, QString()},
                       {u"local_demux_id"_s, state == "connected"_L1 ? 1 : 0},
                       {u"speaking"_s, false},
                       {u"count"_s, int(participants.size()) + (state == "connected"_L1 ? 1 : 0)},
                       {u"full"_s, false},
                       {u"participants"_s, participants}};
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

        // Rang here and was taken, turned down or busy on another device of ours: over at once, saying where.
        const QList<std::pair<QString, QString>> elsewhere{{u"accepted_elsewhere"_s, u"Answered on another device"_s},
                                                           {u"declined_elsewhere"_s, u"Declined on another device"_s},
                                                           {u"busy_elsewhere"_s, u"Busy on another device"_s}};
        for (const auto &[reason, text] : elsewhere) {
            core->emitEvent(u"call_state"_s, callState(u"incoming"_s));
            QVERIFY(call->active());
            core->emitEvent(u"call_state"_s, callState(u"ended"_s, u"incoming"_s, reason));
            QVERIFY(!call->active());
            QVERIFY(!call->keepAwake());
            QCOMPARE(call->reason(), reason);
            QCOMPARE(call->stateText(), text);
        }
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

    // A group call: started here it is "0" until the SFU names it, the same call afterwards; its devices are a model
    // whose rows stay in place while devices come, change and go.
    void groupCall()
    {
        CallSession *call = api->call();
        CallParticipantModel *model = call->participants();
        QSignalSpy started(call, &CallSession::started);
        QSignalSpy inserted(model, &QAbstractItemModel::rowsInserted);
        QSignalSpy removed(model, &QAbstractItemModel::rowsRemoved);
        QSignalSpy moved(model, &QAbstractItemModel::rowsMoved);
        QSignalSpy changedRows(model, &QAbstractItemModel::dataChanged);
        QSignalSpy reset(model, &QAbstractItemModel::modelReset);

        QVERIFY(call->start(u"g:group"_s, false) > 0);
        QCOMPARE(lastCommand().value(u"thread").toString(), u"g:group"_s);
        core->emitEvent(u"call_state"_s, groupState(u"0"_s, u"connecting"_s, {}));
        QCOMPARE(started.size(), 1);
        QVERIFY(call->group());
        QCOMPARE(call->stateText(), u"Connecting…"_s);
        QCOMPARE(model->count(), 0);

        core->emitEvent(u"call_state"_s, groupState(u"77"_s, u"connected"_s, {participant(10, u"aci-a"_s), participant(20, u"aci-b"_s, true)}));
        QCOMPARE(started.size(), 1);
        QCOMPARE(call->callId(), u"77"_s);
        QCOMPARE(call->count(), 3);
        QCOMPARE(model->demuxIds(), (QList<quint32>{10, 20}));
        QCOMPARE(inserted.size(), 2);
        QCOMPARE(model->index(1).data(CallParticipantModel::VideoRole).toBool(), true);
        QCOMPARE(model->index(0).data(CallParticipantModel::AciRole).toString(), u"aci-a"_s);
        QVERIFY(!model->index(0).data(CallParticipantModel::NameRole).toString().isEmpty());
        QCOMPARE(model->mainSpeaker(), 0);
        // Another device has its camera on: the screen stays on.
        QVERIFY(call->keepScreenOn());

        // b speaks and turns the camera off, c joins, a leaves: one removal, one insertion, changes in place.
        inserted.clear();
        changedRows.clear();
        QJsonObject b = participant(20, u"aci-b"_s, false, 5000);
        b.insert(u"speaking"_s, true);
        core->emitEvent(u"call_state"_s, groupState(u"77"_s, u"connected"_s, {b, participant(30, u"aci-c"_s)}));
        QCOMPARE(model->demuxIds(), (QList<quint32>{20, 30}));
        QCOMPARE(removed.size(), 1);
        QCOMPARE(inserted.size(), 1);
        QCOMPARE(moved.size(), 0);
        QCOMPARE(reset.size(), 0);
        QVERIFY(changedRows.size() >= 1);
        QVERIFY(model->index(0).data(CallParticipantModel::SpeakingRole).toBool());
        QCOMPARE(model->mainSpeaker(), 20);
        QVERIFY(model->index(0).data(CallParticipantModel::MainSpeakerRole).toBool());
        QVERIFY(!model->index(1).data(CallParticipantModel::MainSpeakerRole).toBool());
        QVERIFY(!call->keepScreenOn());

        // A new order moves rows instead of rebuilding them.
        core->emitEvent(u"call_state"_s, groupState(u"77"_s, u"connected"_s, {participant(30, u"aci-c"_s), participant(20, u"aci-b"_s, false, 5000)}));
        QCOMPARE(model->demuxIds(), (QList<quint32>{30, 20}));
        QCOMPARE(moved.size(), 1);
        QCOMPARE(reset.size(), 0);

        // The tiles' sizes go to the SFU, the devices without a tile on screen get none; the same sizes once.
        call->requestVideo({QVariantMap{{u"demux_id"_s, 30}, {u"width"_s, 400}, {u"height"_s, 300}}});
        QCOMPARE(lastCommand().value(u"cmd").toString(), u"call_video_request"_s);
        QCOMPARE(lastCommand().value(u"call_id").toString(), u"77"_s);
        const QJsonArray requests = lastCommand().value(u"requests").toArray();
        QCOMPARE(requests.size(), 2);
        QCOMPARE(requests[0][u"demux_id"].toInt(), 30);
        QCOMPARE(requests[0][u"width"].toInt(), 400);
        QCOMPARE(requests[1][u"demux_id"].toInt(), 20);
        QCOMPARE(requests[1][u"height"].toInt(), 0);
        const qsizetype sent = core->commands.size();
        call->requestVideo({QVariantMap{{u"demux_id"_s, 30}, {u"width"_s, 400}, {u"height"_s, 300}}});
        QCOMPARE(core->commands.size(), sent);

        // Leaving: the model empties, the end is readable; starting again (still "0") is a new call.
        core->emitEvent(u"call_state"_s, groupState(u"77"_s, u"ended"_s, {}, u"full"_s));
        QCOMPARE(model->count(), 0);
        QCOMPARE(call->stateText(), u"The call is full"_s);
        core->emitEvent(u"call_state"_s, groupState(u"0"_s, u"ended"_s, {}, u"failed"_s));
        core->emitEvent(u"call_state"_s, groupState(u"0"_s, u"connecting"_s, {}));
        QCOMPARE(started.size(), 2);
        core->emitEvent(u"call_state"_s, groupState(u"0"_s, u"ended"_s, {}, u"hangup_local"_s));

        // Opening a group asks for its call, quietly; a person's chat has none.
        call->peek(u"g:group"_s);
        QCOMPARE(lastCommand().value(u"cmd").toString(), u"group_call_peek"_s);
        QSignalSpy failed(api, &SigmoApi::commandFailed);
        answer(false, u"not_member"_s);
        QCOMPARE(failed.size(), 0);
        const qsizetype peeked = core->commands.size();
        call->peek(u"c:peer"_s);
        QCOMPARE(core->commands.size(), peeked);
    }

    // A full call and a group we are not in say why joining failed.
    void groupErrors()
    {
        QCOMPARE(api->errorText(u"call_start"_s, u"full"_s), u"Call failed: the call has reached its maximum number of participants"_s);
        QCOMPARE(api->errorText(u"call_start"_s, u"not_member"_s), u"Call failed: you are not a member of this group"_s);
    }

    // "Call back" calls a person again; in a group it only joins a running call, else the group's chat opens.
    void groupCallBack()
    {
        CallSession *call = api->call();
        QVERIFY(!call->active());
        const auto peekAnswer = [this](bool ok, const QJsonValue &groupCall) {
            QCOMPARE(lastCommand().value(u"cmd").toString(), u"group_call_peek"_s);
            core->emitEvent(u"result"_s, QJsonObject{{u"id"_s, core->commands.size()}, {u"cmd"_s, u"group_call_peek"_s}, {u"ok"_s, ok},
                                                     {u"error"_s, ok ? QString() : u"offline"_s},
                                                     {u"data"_s, QJsonObject{{u"group_call"_s, groupCall}}}});
        };
        QSignalSpy opened(api, &SigmoApi::openThreadRequested);
        QSignalSpy failed(api, &SigmoApi::commandFailed);

        call->callBack(u"c:peer"_s, true);
        QCOMPARE(lastCommand().value(u"cmd").toString(), u"call_start"_s);
        QCOMPARE(lastCommand().value(u"thread").toString(), u"c:peer"_s);
        QVERIFY(lastCommand().value(u"video").toBool());

        // No call runs: the chat opens, nothing is started.
        call->callBack(u"g:group"_s, false);
        peekAnswer(true, QJsonValue());
        QCOMPARE(opened.size(), 1);
        QCOMPARE(opened[0][0].toString(), u"g:group"_s);
        QCOMPARE(lastCommand().value(u"cmd").toString(), u"group_call_peek"_s);
        // Full, or the peek failed: the chat as well, quietly.
        call->callBack(u"g:group"_s, false);
        peekAnswer(true, QJsonObject{{u"call_id"_s, u"5"_s}, {u"count"_s, 8}, {u"full"_s, true}});
        call->callBack(u"g:group"_s, false);
        peekAnswer(false, QJsonValue());
        QCOMPARE(opened.size(), 3);
        QCOMPARE(failed.size(), 0);

        // A call runs: joined, without ringing.
        call->callBack(u"g:group"_s, true);
        peekAnswer(true, QJsonObject{{u"call_id"_s, u"5"_s}, {u"count"_s, 2}, {u"full"_s, false}});
        QCOMPARE(opened.size(), 3);
        QCOMPARE(lastCommand().value(u"cmd").toString(), u"call_start"_s);
        QCOMPARE(lastCommand().value(u"thread").toString(), u"g:group"_s);
        QVERIFY(lastCommand().value(u"video").toBool());
        QCOMPARE(lastCommand().value(u"ring").toBool(true), false);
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
            video.deliverRemote(7, 4, 2, reinterpret_cast<const uchar *>(frame.constData()), frame.size());
            // Too short for its size: dropped.
            video.deliverRemote(7, 64, 64, reinterpret_cast<const uchar *>(frame.constData()), frame.size());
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

    // In a group call each device's frames go to its tile; the 1:1 picture and devices without a tile get none.
    void groupFrames()
    {
        CallVideo video;
        QVideoSink single, first, second;
        video.setRemoteSink(&single);
        video.setGroup(true);
        video.setParticipantSink(1, &first);
        video.setParticipantSink(2, &second);
        QCOMPARE(video.participantSink(2), &second);
        const QByteArray frame = QByteArray(8, char(200)) + QByteArray(4, char(128));
        std::thread library([&video, &frame] {
            const auto *data = reinterpret_cast<const uchar *>(frame.constData());
            video.deliverRemote(2, 4, 2, data, frame.size());
            video.deliverRemote(3, 4, 2, data, frame.size());
        });
        library.join();
        QTRY_VERIFY(second.videoFrame().isValid());
        QTest::qWait(50);
        QVERIFY(!first.videoFrame().isValid());
        QVERIFY(!single.videoFrame().isValid());
        {
            // A tile that went away takes its sink with it.
            auto *gone = new QVideoSink;
            video.setParticipantSink(4, gone);
            delete gone;
            QCOMPARE(video.participantSink(4), nullptr);
        }
        video.clearRemote();
        QVERIFY(!second.videoFrame().isValid());
        video.setGroup(false);
        video.deliverRemote(2, 4, 2, reinterpret_cast<const uchar *>(frame.constData()), frame.size());
        QTRY_VERIFY(single.videoFrame().isValid());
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

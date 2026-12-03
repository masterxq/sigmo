// SPDX-License-Identifier: AGPL-3.0-or-later
// CallSession against a stand-in core: state from call_state and call_active, commands with the call id, a build
// without calls, the log model.
#include "CallLogModel.h"
#include "CallSession.h"
#include "Fakes.h"
#include "SigmoApi.h"
#include "SigmoModels.h"
#include "platform/ContactDirectory.h"

#include <QJsonArray>
#include <QSignalSpy>
#include <QTest>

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

    // A build without calls answers calls_unavailable: the buttons go away, the user learns why.
    void unavailable()
    {
        CallSession *call = api->call();
        QSignalSpy failed(api, &SigmoApi::commandFailed);
        QSignalSpy available(call, &CallSession::availableChanged);
        QVERIFY(call->available());
        call->start(u"c:peer"_s, false);
        answer(false, u"calls_unavailable"_s);
        QVERIFY(!call->available());
        QCOMPARE(available.size(), 1);
        QCOMPARE(failed.size(), 1);
        QVERIFY(failed[0][3].toString().contains(u"cannot make calls"_s));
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
};

QTEST_MAIN(TestCallSession)
#include "tst_callsession.moc"

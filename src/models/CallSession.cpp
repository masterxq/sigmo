// SPDX-License-Identifier: AGPL-3.0-or-later
#include "CallSession.h"

#include "CallParticipantModel.h"
#include "CallVideo.h"
#include "SigmoApi.h"
#include "log/LogCategories.h"

#include <KLocalizedString>

#include <QJsonArray>
#include <QSet>

#include <algorithm>

using namespace Qt::StringLiterals;

CallSession::CallSession(SigmoApi *api)
    : QObject(api)
    , m_api(api)
    , m_video(new CallVideo(this))
    , m_participants(new CallParticipantModel(api, this))
{
    connect(m_video, &CallVideo::sinksChanged, this, &CallSession::videoSinksChanged);
    connect(m_video, &CallVideo::cameraChanged, this, &CallSession::cameraChanged);
    // Without a picture the other side would see black: the own video goes off.
    connect(m_video, &CallVideo::cameraFailed, this, [this] {
        if (localVideo())
            setLocalVideo(false);
    });
    if (CoreBackend *core = m_api->core())
        connect(core, &CoreBackend::event, this, &CallSession::onCoreEvent);
    connect(m_api, &SigmoApi::contactsChanged, this, &CallSession::updatePeer);
    connect(m_api, &SigmoApi::commandFinished, this, [this](qint64 id, bool ok, const QString &, const QVariantMap &data) {
        onCommandFinished(id, ok, data);
    });
}

bool CallSession::active() const
{
    const QString s = state();
    return !s.isEmpty() && s != "ended"_L1;
}

bool CallSession::keepScreenOn() const
{
    if (!active())
        return false;
    if (group()) {
        const QJsonArray devices = m_state.value(u"participants").toArray();
        return localVideo() || std::any_of(devices.begin(), devices.end(), [](const QJsonValue &d) { return d[u"video"].toBool(); });
    }
    return video() && (localVideo() || remoteVideo());
}

QString CallSession::ringerName() const
{
    const QString ringer = m_state.value(u"ringer").toString();
    return ringer.isEmpty() ? QString() : m_api->displayName(ringer);
}

QVideoSink *CallSession::remoteVideoSink() const
{
    return m_video->remoteSink();
}

void CallSession::setRemoteVideoSink(QVideoSink *sink)
{
    m_video->setRemoteSink(sink);
}

QVideoSink *CallSession::localVideoSink() const
{
    return m_video->localSink();
}

void CallSession::setLocalVideoSink(QVideoSink *sink)
{
    m_video->setLocalSink(sink);
}

bool CallSession::cameraAvailable() const
{
    return m_video->cameraAvailable();
}

int CallSession::cameraCount() const
{
    return m_video->cameraCount();
}

bool CallSession::frontCamera() const
{
    return m_video->frontCamera();
}

void CallSession::switchCamera()
{
    m_video->switchCamera();
}

void CallSession::shutdown()
{
    m_video->shutdown();
}

void CallSession::setParticipantVideoSink(int demuxId, QVideoSink *sink)
{
    m_video->setParticipantSink(quint32(demuxId), sink);
}

void CallSession::requestVideo(const QVariantList &requests)
{
    if (!group() || !active() || callId() == "0"_L1)
        return;
    QJsonArray sizes;
    QSet<quint32> shown;
    for (const QVariant &r : requests) {
        const QVariantMap m = r.toMap();
        const quint32 demuxId = m.value(u"demux_id"_s).toUInt();
        shown.insert(demuxId);
        sizes.append(QJsonObject{{u"demux_id"_s, qint64(demuxId)},
                                 {u"width"_s, qMax(0, m.value(u"width"_s).toInt())},
                                 {u"height"_s, qMax(0, m.value(u"height"_s).toInt())}});
    }
    // Devices without a tile on screen get no video (as Desktop).
    for (const quint32 demuxId : m_participants->demuxIds()) {
        if (!shown.contains(demuxId))
            sizes.append(QJsonObject{{u"demux_id"_s, qint64(demuxId)}, {u"width"_s, 0}, {u"height"_s, 0}});
    }
    if (sizes == m_videoRequests && callId() == m_videoRequestsCall)
        return;
    m_videoRequests = sizes;
    m_videoRequestsCall = callId();
    m_api->claim(m_api->command(u"call_video_request"_s, {{u"call_id"_s, callId()}, {u"requests"_s, sizes}}));
}

void CallSession::peek(const QString &thread)
{
    if (!m_available || !thread.startsWith("g:"_L1))
        return;
    m_api->claim(m_api->command(u"group_call_peek"_s, {{u"thread"_s, thread}}));
}

void CallSession::refresh()
{
    CoreBackend *core = m_api->core();
    if (!core)
        return;
    const bool available = core->query({{u"q"_s, u"calls_available"_s}}).toBool();
    if (available != m_available) {
        m_available = available;
        qCInfo(lcCall) << "calls available:" << available;
        Q_EMIT availableChanged();
    }
    const QJsonValue v = core->query({{u"q"_s, u"call_active"_s}});
    if (v.isObject()) {
        apply(v.toObject());
    } else if (active()) {
        // The call ended while nobody listened (core restarted).
        QJsonObject ended = m_state;
        ended.insert(u"state"_s, u"ended"_s);
        ended.insert(u"reason"_s, u"failed"_s);
        apply(ended);
    }
}

void CallSession::onCoreEvent(const QString &type, const QJsonObject &payload)
{
    if (type == "call_state"_L1) {
        QJsonObject state = payload;
        state.remove(u"ev"_s);
        apply(state);
    }
}

void CallSession::apply(const QJsonObject &state)
{
    if (state == m_state)
        return;
    const QString id = state.value(u"call_id").toString();
    // A group call started here is "0" until the SFU names it; it is the same call afterwards.
    const bool named = callId() == "0"_L1 && active() && state.value(u"thread").toString() == thread();
    const QString next = state.value(u"state").toString();
    const bool nextActive = !next.isEmpty() && next != "ended"_L1;
    // After an ended call anything that goes on is a new one (a group call started again is "0" again).
    const bool newCall = (id != callId() && !named) || (!active() && nextActive);
    if (newCall) {
        m_video->clearRemote();
        m_video->refreshCamera();
    }
    const QString before = newCall ? QString() : this->state();
    const QString threadBefore = thread();
    m_state = state;
    if (before != this->state())
        qCInfo(lcCall) << "call" << (incoming() ? "incoming" : "outgoing") << (group() ? "group" : "") << "state" << this->state() << reason();
    if (thread() != threadBefore)
        updatePeer();
    m_video->setGroup(group());
    m_participants->update(active() ? m_state.value(u"participants").toArray() : QJsonArray());
    m_video->setCameraActive(active() && localVideo());
    Q_EMIT changed();
    if (newCall && active())
        Q_EMIT started();
}

void CallSession::updatePeer()
{
    const QVariantMap peer = thread().isEmpty() ? QVariantMap() : m_api->thread(thread());
    if (peer == m_peer)
        return;
    m_peer = peer;
    Q_EMIT peerChanged();
}

qint64 CallSession::start(const QString &thread, bool video)
{
    if (thread.isEmpty())
        return -1;
    if (active()) {
        // One call at a time; the user is taken to the running one.
        Q_EMIT showRequested();
        return -1;
    }
    // The call page opens with the state "outgoing".
    return m_api->command(u"call_start"_s, {{u"thread"_s, thread}, {u"video"_s, video}});
}

qint64 CallSession::callBack(const QString &thread, bool video)
{
    if (!thread.startsWith("g:"_L1))
        return start(thread, video);
    if (active()) {
        Q_EMIT showRequested();
        return -1;
    }
    // Whether the group's call still runs: a fresh peek decides.
    const qint64 id = m_api->command(u"group_call_peek"_s, {{u"thread"_s, thread}});
    m_api->claim(id);
    m_callBacks.insert(id, {thread, video});
    return id;
}

void CallSession::onCommandFinished(qint64 id, bool ok, const QVariantMap &data)
{
    const auto it = m_callBacks.constFind(id);
    if (it == m_callBacks.cend())
        return;
    const CallBack callBack = *it;
    m_callBacks.erase(it);
    const QVariantMap running = data.value(u"group_call"_s).toMap();
    if (ok && !running.isEmpty() && !running.value(u"full"_s).toBool() && !active()) {
        qCInfo(lcCall) << "call back: joining the running group call";
        m_api->command(u"call_start"_s, {{u"thread"_s, callBack.thread}, {u"video"_s, callBack.video}, {u"ring"_s, false}});
    } else {
        qCInfo(lcCall) << "call back: no group call to join, opening the chat";
        m_api->openThread(callBack.thread);
    }
}

qint64 CallSession::accept(bool video)
{
    if (state() != "incoming"_L1)
        return -1;
    const qint64 id = m_api->command(u"call_accept"_s, {{u"call_id"_s, callId()}, {u"video"_s, video && cameraAvailable()}});
    Q_EMIT showRequested();
    return id;
}

qint64 CallSession::decline()
{
    if (state() != "incoming"_L1)
        return -1;
    return m_api->command(u"call_decline"_s, {{u"call_id"_s, callId()}});
}

qint64 CallSession::hangup()
{
    if (!active())
        return -1;
    return m_api->command(u"call_hangup"_s, {{u"call_id"_s, callId()}});
}

qint64 CallSession::setMic(bool on)
{
    if (!active())
        return -1;
    return m_api->command(u"call_set"_s, {{u"call_id"_s, callId()}, {u"mic"_s, on}});
}

qint64 CallSession::setLocalVideo(bool on)
{
    if (!active() || (on && !cameraAvailable()))
        return -1;
    return m_api->command(u"call_set"_s, {{u"call_id"_s, callId()}, {u"video"_s, on}});
}

qint64 CallSession::deleteLogEntries(const QStringList &callIds)
{
    if (callIds.isEmpty())
        return -1;
    return m_api->command(u"call_log_delete"_s, {{u"call_ids"_s, QJsonArray::fromStringList(callIds)}});
}

qint64 CallSession::clearLog()
{
    return m_api->command(u"call_log_clear"_s, {});
}

QString CallSession::stateText() const
{
    const QString s = state();
    if (s == "incoming"_L1 && group()) {
        const QString ringer = ringerName();
        return ringer.isEmpty() ? i18nc("@info call state", "Incoming group call")
                                : i18nc("@info call state, %1 is a name", "%1 is calling the group", ringer);
    }
    if (s == "incoming"_L1)
        return video() ? i18nc("@info call state", "Incoming video call") : i18nc("@info call state", "Incoming call");
    if (s == "outgoing"_L1)
        return i18nc("@info call state", "Calling…");
    if (s == "ringing"_L1)
        return i18nc("@info call state", "Ringing…");
    if (s == "connecting"_L1)
        return i18nc("@info call state", "Connecting…");
    if (s == "reconnecting"_L1)
        return i18nc("@info call state", "Reconnecting…");
    if (s == "connected"_L1)
        return {};
    if (s != "ended"_L1)
        return {};
    const QString r = reason();
    if (r == "declined_remote"_L1)
        return i18nc("@info call ended", "Declined");
    if (r == "declined_local"_L1)
        return i18nc("@info call ended", "You declined");
    if (r == "busy"_L1)
        return i18nc("@info call ended", "Busy");
    if (r == "accepted_elsewhere"_L1)
        return i18nc("@info call ended", "Answered on another device");
    if (r == "declined_elsewhere"_L1)
        return i18nc("@info call ended", "Declined on another device");
    if (r == "busy_elsewhere"_L1)
        return i18nc("@info call ended", "Busy on another device");
    if (r == "missed"_L1)
        return incoming() ? i18nc("@info call ended", "Missed call") : i18nc("@info call ended", "No answer");
    if (r == "need_permission"_L1)
        return i18nc("@info call ended", "The call could not be made. They have to accept your message request first.");
    if (r == "failed"_L1)
        return i18nc("@info call ended", "Connection failed");
    if (r == "too_old"_L1)
        return i18nc("@info call ended", "Missed call");
    if (r == "full"_L1)
        return i18nc("@info call ended", "The call is full");
    if (r == "removed"_L1)
        return i18nc("@info call ended", "You were removed from the call");
    return i18nc("@info call ended", "Call ended");
}

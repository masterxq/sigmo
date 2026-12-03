// SPDX-License-Identifier: AGPL-3.0-or-later
#include "CallSession.h"

#include "CallVideo.h"
#include "SigmoApi.h"
#include "log/LogCategories.h"

#include <KLocalizedString>

#include <QJsonArray>

using namespace Qt::StringLiterals;

CallSession::CallSession(SigmoApi *api)
    : QObject(api)
    , m_api(api)
    , m_video(new CallVideo(this))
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
    connect(m_api, &SigmoApi::commandFinished, this, [this](qint64 id, bool ok, const QString &error) {
        if (!m_commands.remove(id) || ok || error != "calls_unavailable"_L1 || !m_available)
            return;
        qCInfo(lcCall) << "calls are not available in this build";
        m_available = false;
        Q_EMIT availableChanged();
    });
}

bool CallSession::active() const
{
    const QString s = state();
    return !s.isEmpty() && s != "ended"_L1;
}

bool CallSession::keepScreenOn() const
{
    return active() && video() && (localVideo() || remoteVideo());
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

void CallSession::refresh()
{
    CoreBackend *core = m_api->core();
    if (!core)
        return;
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
    const bool newCall = state.value(u"call_id").toString() != callId();
    if (newCall) {
        m_video->clearRemote();
        m_video->refreshCamera();
    }
    const QString before = newCall ? QString() : this->state();
    const QString threadBefore = thread();
    m_state = state;
    if (before != this->state())
        qCInfo(lcCall) << "call" << (incoming() ? "incoming" : "outgoing") << "state" << this->state() << reason();
    if (thread() != threadBefore)
        updatePeer();
    m_video->setCameraActive(active() && localVideo());
    Q_EMIT changed();
}

void CallSession::updatePeer()
{
    const QVariantMap peer = thread().isEmpty() ? QVariantMap() : m_api->thread(thread());
    if (peer == m_peer)
        return;
    m_peer = peer;
    Q_EMIT peerChanged();
}

qint64 CallSession::run(const QString &cmd, const QJsonObject &fields)
{
    const qint64 id = m_api->command(cmd, fields);
    if (id > 0)
        m_commands.insert(id);
    return id;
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
    return run(u"call_start"_s, {{u"thread"_s, thread}, {u"video"_s, video}});
}

qint64 CallSession::accept(bool video)
{
    if (state() != "incoming"_L1)
        return -1;
    const qint64 id = run(u"call_accept"_s, {{u"call_id"_s, callId()}, {u"video"_s, video && cameraAvailable()}});
    Q_EMIT showRequested();
    return id;
}

qint64 CallSession::decline()
{
    if (state() != "incoming"_L1)
        return -1;
    return run(u"call_decline"_s, {{u"call_id"_s, callId()}});
}

qint64 CallSession::hangup()
{
    if (!active())
        return -1;
    return run(u"call_hangup"_s, {{u"call_id"_s, callId()}});
}

qint64 CallSession::setMic(bool on)
{
    if (!active())
        return -1;
    return run(u"call_set"_s, {{u"call_id"_s, callId()}, {u"mic"_s, on}});
}

qint64 CallSession::setLocalVideo(bool on)
{
    if (!active() || (on && !cameraAvailable()))
        return -1;
    return run(u"call_set"_s, {{u"call_id"_s, callId()}, {u"video"_s, on}});
}

qint64 CallSession::deleteLogEntries(const QStringList &callIds)
{
    if (callIds.isEmpty())
        return -1;
    return run(u"call_log_delete"_s, {{u"call_ids"_s, QJsonArray::fromStringList(callIds)}});
}

qint64 CallSession::clearLog()
{
    return run(u"call_log_clear"_s, {});
}

QString CallSession::stateText() const
{
    const QString s = state();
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
    return i18nc("@info call ended", "Call ended");
}

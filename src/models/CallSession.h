// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QHash>
#include <QJsonArray>
#include <QJsonObject>
#include <QObject>
#include <QPointer>
#include <QVariantMap>

class CallParticipantModel;
class CallVideo;
class QVideoSink;
class SigmoApi;

Q_MOC_INCLUDE(<QVideoSink>)
Q_MOC_INCLUDE("CallParticipantModel.h")

// The call of this process (at most one at a time, docs/schnittstelle.md "Anrufe", "Gruppenanrufe"), for QML as
// Sigmo.call. A group call has the same state and commands; its devices are the participants model, their pictures
// go to the sinks of their tiles (setParticipantVideoSink), and the tiles' sizes to the SFU (requestVideo).
//
// State: the last call_state of the core, also after the window was rebuilt (query call_active). An ended call keeps
// its fields with state "ended" (and active false) until the next call, so a page can still say how it ended.
// Commands: call_* through SigmoApi (failures come as commandFailed with a readable text). `available` comes from
// the core (query calls_available): without calls in the build or without the calling library the UI hides its
// call buttons.
//
// Platform duties follow two properties: keepAwake (ringing or talking: no suspend) and keepScreenOn (a video call
// in progress); the program connects them to the inhibitors (Services).
class CallSession : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool available READ available NOTIFY availableChanged)
    // A call that has not ended: ringing here or there, connecting or talking.
    Q_PROPERTY(bool active READ active NOTIFY changed)
    Q_PROPERTY(QString callId READ callId NOTIFY changed)
    Q_PROPERTY(QString thread READ thread NOTIFY changed)
    // The other side called us.
    Q_PROPERTY(bool incoming READ incoming NOTIFY changed)
    // A group call (thread "g:…").
    Q_PROPERTY(bool group READ group NOTIFY changed)
    // "" (no call yet), incoming, outgoing, ringing, connecting, connected, reconnecting, ended
    Q_PROPERTY(QString state READ state NOTIFY changed)
    // Only for "ended": hangup_local, hangup_remote, declined_local, declined_remote, busy, accepted_elsewhere, ...
    Q_PROPERTY(QString reason READ reason NOTIFY changed)
    // Started as a video call.
    Q_PROPERTY(bool video READ video NOTIFY changed)
    // Own microphone on (not muted), own camera sending.
    Q_PROPERTY(bool mic READ mic NOTIFY changed)
    Q_PROPERTY(bool localVideo READ localVideo NOTIFY changed)
    // The other side sends video, is not muted.
    Q_PROPERTY(bool remoteVideo READ remoteVideo NOTIFY changed)
    Q_PROPERTY(bool remoteAudio READ remoteAudio NOTIFY changed)
    // Media go through a relay (TURN).
    Q_PROPERTY(bool relayed READ relayed NOTIFY changed)
    // ms since epoch when the call was connected, 0 before.
    Q_PROPERTY(qint64 connectedAt READ connectedAt NOTIFY changed)
    // Group calls: who lets it ring here (name, "" for none), devices in the call (this one included once joined),
    // the call is full, this device speaks, the other devices.
    Q_PROPERTY(QString ringerName READ ringerName NOTIFY changed)
    Q_PROPERTY(int count READ count NOTIFY changed)
    Q_PROPERTY(bool full READ full NOTIFY changed)
    Q_PROPERTY(bool speaking READ speaking NOTIFY changed)
    Q_PROPERTY(CallParticipantModel *participants READ participants CONSTANT)
    // The chat of the call with title and avatar resolved (SigmoApi::thread).
    Q_PROPERTY(QVariantMap peer READ peer NOTIFY peerChanged)
    // Ringing here, ringing there or in conversation: the system must not suspend.
    Q_PROPERTY(bool keepAwake READ keepAwake NOTIFY changed)
    // A video call with own or remote video: the screen stays on.
    Q_PROPERTY(bool keepScreenOn READ keepScreenOn NOTIFY changed)
    // Readable state or end of the call ("Ringing…", "Declined"); empty while connected.
    Q_PROPERTY(QString stateText READ stateText NOTIFY changed)
    // Where the pictures go: the page's VideoOutputs (CallVideo).
    Q_PROPERTY(QVideoSink *remoteVideoSink READ remoteVideoSink WRITE setRemoteVideoSink NOTIFY videoSinksChanged)
    Q_PROPERTY(QVideoSink *localVideoSink READ localVideoSink WRITE setLocalVideoSink NOTIFY videoSinksChanged)
    // Own camera: there is one (the camera button works), more than one (switching works), the front one is used.
    Q_PROPERTY(bool cameraAvailable READ cameraAvailable NOTIFY cameraChanged)
    Q_PROPERTY(int cameraCount READ cameraCount NOTIFY cameraChanged)
    Q_PROPERTY(bool frontCamera READ frontCamera NOTIFY cameraChanged)

public:
    explicit CallSession(SigmoApi *api);

    bool available() const { return m_available; }
    bool active() const;
    QString callId() const { return m_state.value(QLatin1String("call_id")).toString(); }
    QString thread() const { return m_state.value(QLatin1String("thread")).toString(); }
    bool incoming() const { return m_state.value(QLatin1String("direction")).toString() == QLatin1String("incoming"); }
    bool group() const { return m_state.value(QLatin1String("group")).toBool(); }
    QString state() const { return m_state.value(QLatin1String("state")).toString(); }
    QString reason() const { return m_state.value(QLatin1String("reason")).toString(); }
    bool video() const { return m_state.value(QLatin1String("video")).toBool(); }
    bool mic() const { return m_state.value(QLatin1String("mic")).toBool(true); }
    bool localVideo() const { return m_state.value(QLatin1String("local_video")).toBool(); }
    bool remoteVideo() const { return m_state.value(QLatin1String("remote_video")).toBool(); }
    bool remoteAudio() const { return m_state.value(QLatin1String("remote_audio")).toBool(true); }
    bool relayed() const { return m_state.value(QLatin1String("relayed")).toBool(); }
    qint64 connectedAt() const { return m_state.value(QLatin1String("connected_at")).toInteger(); }
    QString ringerName() const;
    int count() const { return m_state.value(QLatin1String("count")).toInt(); }
    bool full() const { return m_state.value(QLatin1String("full")).toBool(); }
    bool speaking() const { return m_state.value(QLatin1String("speaking")).toBool(); }
    CallParticipantModel *participants() const { return m_participants; }
    QVariantMap peer() const { return m_peer; }
    bool keepAwake() const { return active(); }
    bool keepScreenOn() const;
    // The process ends: the camera stops and no video frame comes in any more (the core hangs up itself).
    void shutdown();
    QVideoSink *remoteVideoSink() const;
    void setRemoteVideoSink(QVideoSink *sink);
    QVideoSink *localVideoSink() const;
    void setLocalVideoSink(QVideoSink *sink);
    bool cameraAvailable() const;
    int cameraCount() const;
    bool frontCamera() const;

    // Commands; each returns the command id (see SigmoApi), -1 when there is nothing to act on.
    // Calls the person of a one-to-one chat; in a group joins its call or starts one (ringing as the core decides).
    Q_INVOKABLE qint64 start(const QString &thread, bool video);
    // "Call back" on a call that is over (notification, call log): calls the person again; in a group only joins
    // the call that runs now (no new call that rings everybody), without one the group's chat opens.
    Q_INVOKABLE qint64 callBack(const QString &thread, bool video);
    // Takes the ringing call, with the own camera on when video is true.
    Q_INVOKABLE qint64 accept(bool video);
    Q_INVOKABLE qint64 decline();
    // Ends the call, or stops calling.
    Q_INVOKABLE qint64 hangup();
    Q_INVOKABLE qint64 setMic(bool on);
    Q_INVOKABLE qint64 setLocalVideo(bool on);
    // Call log: removes entries (call ids), or all of them.
    Q_INVOKABLE qint64 deleteLogEntries(const QStringList &callIds);
    Q_INVOKABLE qint64 clearLog();

    Q_INVOKABLE void switchCamera();

    // Group calls: the tile of the device demuxId shows its pictures in sink (null: none).
    Q_INVOKABLE void setParticipantVideoSink(int demuxId, QVideoSink *sink);
    // The sizes in which the devices are shown, [{demux_id, width, height}] in pixels (0 x 0: not on screen); sent
    // to the SFU when they changed (call_video_request).
    Q_INVOKABLE void requestVideo(const QVariantList &requests);
    // Asks whether a call runs in the group (thread.group_call follows with thread_updated); quiet on failure.
    Q_INVOKABLE void peek(const QString &thread);

    QString stateText() const;

public Q_SLOTS:
    // Takes availability and the running call from the core (queries calls_available, call_active), e.g. after the
    // core started.
    void refresh();

Q_SIGNALS:
    void changed();
    void availableChanged();
    void peerChanged();
    void videoSinksChanged();
    void cameraChanged();
    // A new call: ringing here, or started or joined here.
    void started();
    // The user wants to see the call: accepted it, or tried to start another one.
    void showRequested();

private:
    void onCoreEvent(const QString &type, const QJsonObject &payload);
    void onCommandFinished(qint64 id, bool ok, const QVariantMap &data);
    void apply(const QJsonObject &state);
    void updatePeer();

    SigmoApi *m_api;
    CallVideo *m_video;
    CallParticipantModel *m_participants;
    QJsonObject m_state;
    QVariantMap m_peer;
    // The last video sizes sent (requestVideo) and the call they were for.
    QJsonArray m_videoRequests;
    QString m_videoRequestsCall;
    // callBack in a group: the peek (command id) that decides, and the chat and kind of call.
    struct CallBack {
        QString thread;
        bool video;
    };
    QHash<qint64, CallBack> m_callBacks;
    bool m_available = false;
};

// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QJsonObject>
#include <QObject>
#include <QPointer>
#include <QSet>
#include <QVariantMap>

class CallVideo;
class QVideoSink;
class SigmoApi;

Q_MOC_INCLUDE(<QVideoSink>)

// The call of this process (at most one at a time, docs/schnittstelle.md "Anrufe"), for QML as Sigmo.call.
//
// State: the last call_state of the core, also after the window was rebuilt (query call_active). An ended call keeps
// its fields with state "ended" (and active false) until the next call, so a page can still say how it ended.
// Commands: call_* through SigmoApi (failures come as commandFailed with a readable text). A build without calls
// answers calls_unavailable; from then on `available` is false and the UI hides its call buttons.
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
    QString state() const { return m_state.value(QLatin1String("state")).toString(); }
    QString reason() const { return m_state.value(QLatin1String("reason")).toString(); }
    bool video() const { return m_state.value(QLatin1String("video")).toBool(); }
    bool mic() const { return m_state.value(QLatin1String("mic")).toBool(true); }
    bool localVideo() const { return m_state.value(QLatin1String("local_video")).toBool(); }
    bool remoteVideo() const { return m_state.value(QLatin1String("remote_video")).toBool(); }
    bool remoteAudio() const { return m_state.value(QLatin1String("remote_audio")).toBool(true); }
    bool relayed() const { return m_state.value(QLatin1String("relayed")).toBool(); }
    qint64 connectedAt() const { return m_state.value(QLatin1String("connected_at")).toInteger(); }
    QVariantMap peer() const { return m_peer; }
    bool keepAwake() const { return active(); }
    bool keepScreenOn() const;
    CallVideo *callVideo() const { return m_video; }
    QVideoSink *remoteVideoSink() const;
    void setRemoteVideoSink(QVideoSink *sink);
    QVideoSink *localVideoSink() const;
    void setLocalVideoSink(QVideoSink *sink);
    bool cameraAvailable() const;
    int cameraCount() const;
    bool frontCamera() const;

    // Commands; each returns the command id (see SigmoApi), -1 when there is nothing to act on.
    // Calls the person of a one-to-one chat.
    Q_INVOKABLE qint64 start(const QString &thread, bool video);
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

    QString stateText() const;

public Q_SLOTS:
    // Takes the running call from the core (query call_active), e.g. after the core started.
    void refresh();

Q_SIGNALS:
    void changed();
    void availableChanged();
    void peerChanged();
    void videoSinksChanged();
    void cameraChanged();
    // The user wants to see the call: accepted it, or tried to start another one.
    void showRequested();

private:
    void onCoreEvent(const QString &type, const QJsonObject &payload);
    void apply(const QJsonObject &state);
    void updatePeer();
    qint64 run(const QString &cmd, const QJsonObject &fields);

    SigmoApi *m_api;
    CallVideo *m_video;
    QJsonObject m_state;
    QVariantMap m_peer;
    bool m_available = true;
    // Commands sent from here, to notice calls_unavailable.
    QSet<qint64> m_commands;
};

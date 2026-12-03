// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QHash>
#include <QMutex>
#include <QObject>
#include <QPointer>
#include <QVideoFrame>
#include <QVideoSink>

#include <memory>

class CameraCapture;

// The pictures of a call, past the JSON interface (docs/schnittstelle.md "Anrufe", "Gruppenanrufe"): the frames of
// the other side for the page's big VideoOutput (1:1), those of each device of a group call for its tile (by demux
// id), the own camera for the small picture and for sending.
//
// All arrive on foreign threads (the call library's decoder, GStreamer's streaming thread). They are copied there
// and drawn in the Qt thread; the newest frame wins. The call library is used only in builds with it
// (SIGMO_HAVE_CALLS); without it the camera still shows the own picture.
class CallVideo : public QObject
{
    Q_OBJECT
public:
    explicit CallVideo(QObject *parent = nullptr);
    ~CallVideo() override;

    QVideoSink *remoteSink() const { return m_remote->sink; }
    void setRemoteSink(QVideoSink *sink);
    QVideoSink *localSink() const { return m_local->sink; }
    void setLocalSink(QVideoSink *sink);
    // Group calls: frames of the device demuxId go to sink (null: nowhere), the 1:1 sink gets none.
    void setGroup(bool group);
    void setParticipantSink(quint32 demuxId, QVideoSink *sink);
    QVideoSink *participantSink(quint32 demuxId) const;

    // Any thread: a frame of the device demuxId (any number in a 1:1 call), packed I420 (Y, then U and V of
    // (w+1)/2 x (h+1)/2), upright.
    void deliverRemote(quint32 demuxId, int width, int height, const uchar *i420, qsizetype length);
    // Forgets the last frames of the other side (a new call starts black).
    void clearRemote();

    // Cameras that can send: none on a PC without one or without the camera portal.
    bool cameraAvailable() const;
    int cameraCount() const;
    // The camera in use faces the user (its picture is shown mirrored).
    bool frontCamera() const;
    // Runs the camera while the own video is on.
    void setCameraActive(bool active);
    void switchCamera();
    // Asks again whether there is a camera (a new call).
    void refreshCamera();
    // The process ends: the camera stops and no frame of the call library comes in any more.
    void shutdown();

Q_SIGNALS:
    void sinksChanged();
    void cameraChanged();
    // The camera could not start or broke off (no access, device gone).
    void cameraFailed();

private:
    // A frame handed from a foreign thread to the Qt thread; sink is used in the Qt thread only.
    struct Handoff {
        QPointer<QVideoSink> sink;
        QMutex mutex;
        QVideoFrame pending;
        bool queued = false;
        void clear();
    };
    using HandoffPtr = std::shared_ptr<Handoff>;
    void post(const HandoffPtr &handoff, const QVideoFrame &frame);
    void show(Handoff &handoff);
    void sendFrame(const uchar *i420, qsizetype length, int width, int height, int rotation);

    const HandoffPtr m_remote;
    const HandoffPtr m_local;
    // Where received frames go: m_group and m_participants are read by the library's threads under m_routes.
    mutable QMutex m_routes;
    bool m_group = false;
    QHash<quint32, HandoffPtr> m_participants;
    CameraCapture *m_camera;
};

// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QMutex>
#include <QObject>
#include <QPointer>
#include <QVideoFrame>
#include <QVideoSink>

class CameraCapture;

// The pictures of a call, past the JSON interface (docs/schnittstelle.md "Anrufe"): the frames of the other side for
// the page's big VideoOutput, the own camera for the small one and for sending.
//
// Both kinds arrive on foreign threads (the call library's decoder, GStreamer's streaming thread). They are copied
// there and drawn in the Qt thread; the newest frame wins. The call library is used only in builds with it
// (SIGMO_HAVE_CALLS); without it the camera still shows the own picture.
class CallVideo : public QObject
{
    Q_OBJECT
public:
    explicit CallVideo(QObject *parent = nullptr);
    ~CallVideo() override;

    QVideoSink *remoteSink() const { return m_remote.sink; }
    void setRemoteSink(QVideoSink *sink);
    QVideoSink *localSink() const { return m_local.sink; }
    void setLocalSink(QVideoSink *sink);

    // Any thread: a frame of the other side, packed I420 (Y, then U and V of (w+1)/2 x (h+1)/2), upright.
    void deliverRemote(int width, int height, const uchar *i420, qsizetype length);
    // Forgets the last frame of the other side (a new call starts black).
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

Q_SIGNALS:
    void sinksChanged();
    void cameraChanged();
    // The camera could not start or broke off (no access, device gone).
    void cameraFailed();

private:
    // A frame handed from a foreign thread to the Qt thread.
    struct Handoff {
        QPointer<QVideoSink> sink;
        QMutex mutex;
        QVideoFrame pending;
        bool queued = false;
    };
    void post(Handoff &handoff, const QVideoFrame &frame);
    void show(Handoff &handoff);
    void sendFrame(const uchar *i420, qsizetype length, int width, int height, int rotation);

    Handoff m_remote;
    Handoff m_local;
    CameraCapture *m_camera;
};

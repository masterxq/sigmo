// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QByteArray>
#include <QList>
#include <QObject>
#include <QString>
#include <QVariantMap>

#include <functional>
#include <mutex>

typedef struct _GstElement GstElement;

// The own camera for video calls, the way the platform hands out cameras: the camera portal
// (org.freedesktop.portal.Camera: is there one, may Sigmo use it, a PipeWire connection with the cameras only), the
// stream through GStreamer (pipewiresrc, converted and scaled to I420 of at most 1280x720 at up to 30 frames per
// second). Qt Multimedia in Debian forky reaches cameras only through V4L2, which misses cameras behind libcamera.
//
// Frames go to the frame handler on GStreamer's streaming thread, packed I420.
//
// SIGMO_CAMERA_SOURCE=test stands in two generated cameras (front and back, test patterns) for tests and
// screenshots; =none has no camera. Neither touches the portal or a device.
class CameraCapture : public QObject
{
    Q_OBJECT
public:
    using FrameHandler = std::function<void(const uchar *i420, qsizetype length, int width, int height)>;

    explicit CameraCapture(QObject *parent = nullptr);
    ~CameraCapture() override;

    // Cameras known: 0 until the portal reports one (refresh(), done for every call), then the number found once
    // access was granted (at least 1).
    int count() const { return m_count; }
    // The camera in use (or used next) faces the user.
    bool front() const;
    bool running() const { return m_pipeline != nullptr; }

    // Asks the portal again whether there is a camera.
    void refresh();
    // Runs on the streaming thread; set before start().
    void setFrameHandler(FrameHandler handler);
    // Starts the camera (asks the portal for access the first time); stop() ends it. switchCamera() moves to the
    // next camera, also while running.
    void start();
    void stop();
    void switchCamera();

Q_SIGNALS:
    void changed();
    // The camera could not start or broke off; message for the log.
    void failed(const QString &message);

private Q_SLOTS:
    void onAccessResponse(uint response, const QVariantMap &results);

private:
    struct Device {
        QString name;
        QString target; // object.serial for pipewiresrc, empty for the default camera
        bool front = false;
    };

    void setCount(int count);
    void requestAccess();
    void openRemote();
    void enumerate();
    void launch();
    void fail(const QString &message);
    void deliver(GstElement *sink);

    enum class Source { Portal, Test, None };
    Source m_source = Source::Portal;
    int m_count = 0;
    QList<Device> m_devices;
    int m_current = 0;
    // PipeWire connection from the portal (owned), -1 before access was granted.
    int m_fd = -1;
    bool m_wanted = false;
    bool m_requesting = false;
    GstElement *m_pipeline = nullptr;
    std::mutex m_handlerMutex;
    FrameHandler m_handler;
    QByteArray m_buffer;
};

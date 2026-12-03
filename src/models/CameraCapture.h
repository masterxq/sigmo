// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QByteArray>
#include <QList>
#include <QObject>
#include <QString>
#include <QVariantMap>

#include <atomic>
#include <functional>
#include <mutex>

typedef struct _GstElement GstElement;
class DeviceOrientation;

// The own camera for video calls, the way the platform hands out cameras: the camera portal
// (org.freedesktop.portal.Camera: is there one, may Sigmo use it, a PipeWire connection with the cameras only), the
// stream through GStreamer (pipewiresrc, converted and scaled to I420 of at most 1280x720 at up to 30 frames per
// second). Qt Multimedia in Debian forky reaches cameras only through V4L2, which misses cameras behind libcamera.
//
// Frames go to the frame handler on GStreamer's streaming thread, packed I420, with the clockwise rotation that shows
// them upright: from the mounting of the camera (libcamera's rotation property, as PipeWire passes it on) and how the
// device is held (DeviceOrientation). They are not mirrored; a front camera's own preview is mirrored by the page.
//
// SIGMO_CAMERA_SOURCE=test stands in two generated cameras (front and back, test patterns) for tests and
// screenshots; =none has no camera. Neither touches the portal or a device.
class CameraCapture : public QObject
{
    Q_OBJECT
public:
    using FrameHandler = std::function<void(const uchar *i420, qsizetype length, int width, int height, int rotation)>;

    explicit CameraCapture(QObject *parent = nullptr);
    ~CameraCapture() override;

    // Cameras known: 0 until the portal reports one (refresh(), done for every call), then the number found once
    // access was granted (at least 1).
    int count() const { return m_count; }
    // The camera in use (or used next) faces the user.
    bool front() const;
    bool running() const { return m_pipeline != nullptr; }

    // Clockwise rotation (0, 90, 180, 270) that shows a frame upright: mountRotation is libcamera's (anticlockwise)
    // rotation property of the camera, deviceRotation the clockwise rotation of the device from its natural
    // orientation. As Android's sensor orientation and OrientationEventListener.
    static int frameRotation(int mountRotation, bool front, int deviceRotation);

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
        int rotation = 0; // libcamera's rotation property (api.libcamera.rotation)
    };

    void setCount(int count);
    void requestAccess();
    void openRemote();
    // Stops listening for the answer of the access request.
    void stopListening();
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
    // Object path of the portal's answer to the running access request.
    QString m_request;
    GstElement *m_pipeline = nullptr;
    // Counts the pipelines launched: a late error of an earlier one (switching cameras) does not end the current.
    quint64 m_generation = 0;
    DeviceOrientation *m_orientation;
    // Of the running camera, for the streaming thread: its mounting rotation and whether it faces the user.
    std::atomic<int> m_mountRotation{0};
    std::atomic<bool> m_front{true};
    std::mutex m_handlerMutex;
    FrameHandler m_handler;
    QByteArray m_buffer;
};

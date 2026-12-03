// SPDX-License-Identifier: AGPL-3.0-or-later
#include "CallVideo.h"

#include "CameraCapture.h"

#include <QMetaObject>
#include <QMutexLocker>
#include <QVideoFrameFormat>

#include <cstring>

#if defined(SIGMO_HAVE_CALLS) && SIGMO_HAVE_CALLS
#include <sigmo_calls.h>
#endif

namespace
{
// A QVideoFrame from packed I420, shown turned clockwise by rotation; invalid when the length does not fit the size.
QVideoFrame frameFromI420(int width, int height, const uchar *i420, qsizetype length, int rotation = 0)
{
    const int chromaWidth = (width + 1) / 2;
    const int chromaHeight = (height + 1) / 2;
    if (width <= 0 || height <= 0 || !i420 || length < qsizetype(width) * height + 2 * qsizetype(chromaWidth) * chromaHeight)
        return {};
    QVideoFrame frame(QVideoFrameFormat(QSize(width, height), QVideoFrameFormat::Format_YUV420P));
    if (!frame.map(QVideoFrame::WriteOnly))
        return {};
    const int widths[3] = {width, chromaWidth, chromaWidth};
    const int heights[3] = {height, chromaHeight, chromaHeight};
    const uchar *in = i420;
    for (int plane = 0; plane < 3; ++plane) {
        uchar *out = frame.bits(plane);
        const int stride = frame.bytesPerLine(plane);
        for (int row = 0; row < heights[plane]; ++row) {
            std::memcpy(out + qsizetype(row) * stride, in, size_t(widths[plane]));
            in += widths[plane];
        }
    }
    frame.unmap();
    frame.setRotation(QtVideo::Rotation(rotation));
    return frame;
}
}

CallVideo::CallVideo(QObject *parent)
    : QObject(parent)
    , m_camera(new CameraCapture(this))
{
    connect(m_camera, &CameraCapture::changed, this, &CallVideo::cameraChanged);
    connect(m_camera, &CameraCapture::failed, this, &CallVideo::cameraFailed);
    m_camera->setFrameHandler([this](const uchar *i420, qsizetype length, int width, int height, int rotation) {
        sendFrame(i420, length, width, height, rotation);
        post(m_local, frameFromI420(width, height, i420, length, rotation));
    });
#if defined(SIGMO_HAVE_CALLS) && SIGMO_HAVE_CALLS
    sigmo_calls_video_set_sink(
        [](void *self, uint32_t width, uint32_t height, const uint8_t *i420, size_t length) {
            static_cast<CallVideo *>(self)->deliverRemote(int(width), int(height), i420, qsizetype(length));
        },
        this);
#endif
}

CallVideo::~CallVideo()
{
#if defined(SIGMO_HAVE_CALLS) && SIGMO_HAVE_CALLS
    // Returns once a running call of the sink has ended.
    sigmo_calls_video_set_sink(nullptr, nullptr);
#endif
    m_camera->setFrameHandler({});
    m_camera->stop();
}

void CallVideo::setRemoteSink(QVideoSink *sink)
{
    if (sink == m_remote.sink)
        return;
    m_remote.sink = sink;
    Q_EMIT sinksChanged();
}

void CallVideo::setLocalSink(QVideoSink *sink)
{
    if (sink == m_local.sink)
        return;
    m_local.sink = sink;
    Q_EMIT sinksChanged();
}

void CallVideo::deliverRemote(int width, int height, const uchar *i420, qsizetype length)
{
    post(m_remote, frameFromI420(width, height, i420, length));
}

void CallVideo::post(Handoff &handoff, const QVideoFrame &frame)
{
    if (!frame.isValid())
        return;
    QMutexLocker lock(&handoff.mutex);
    handoff.pending = frame;
    if (handoff.queued)
        return;
    handoff.queued = true;
    QMetaObject::invokeMethod(this, [this, &handoff] { show(handoff); }, Qt::QueuedConnection);
}

void CallVideo::show(Handoff &handoff)
{
    QVideoFrame frame;
    {
        QMutexLocker lock(&handoff.mutex);
        frame = std::exchange(handoff.pending, QVideoFrame());
        handoff.queued = false;
    }
    if (handoff.sink && frame.isValid())
        handoff.sink->setVideoFrame(frame);
}

void CallVideo::clearRemote()
{
    {
        QMutexLocker lock(&m_remote.mutex);
        m_remote.pending = QVideoFrame();
    }
    if (m_remote.sink)
        m_remote.sink->setVideoFrame(QVideoFrame());
}

void CallVideo::sendFrame(const uchar *i420, qsizetype length, int width, int height, int rotation)
{
#if defined(SIGMO_HAVE_CALLS) && SIGMO_HAVE_CALLS
    // Without a call of the main engine the library drops it.
    sigmo_calls_video_send_frame(uint32_t(width), uint32_t(height), SIGMO_CALLS_VIDEO_I420, rotation, i420, size_t(length));
#else
    Q_UNUSED(i420)
    Q_UNUSED(length)
    Q_UNUSED(width)
    Q_UNUSED(height)
    Q_UNUSED(rotation)
#endif
}

bool CallVideo::cameraAvailable() const
{
    return m_camera->count() > 0;
}

int CallVideo::cameraCount() const
{
    return m_camera->count();
}

bool CallVideo::frontCamera() const
{
    return m_camera->front();
}

void CallVideo::setCameraActive(bool active)
{
    if (active == m_camera->running())
        return;
    if (active) {
        m_camera->start();
        return;
    }
    m_camera->stop();
    if (m_local.sink)
        m_local.sink->setVideoFrame(QVideoFrame());
}

void CallVideo::switchCamera()
{
    m_camera->switchCamera();
}

void CallVideo::refreshCamera()
{
    m_camera->refresh();
}

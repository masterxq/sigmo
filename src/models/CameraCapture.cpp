// SPDX-License-Identifier: AGPL-3.0-or-later
#include "CameraCapture.h"

#include "log/LogCategories.h"
#include "platform/DeviceOrientation.h"

#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusPendingCallWatcher>
#include <QDBusPendingReply>
#include <QDBusUnixFileDescriptor>
#include <QDBusVariant>
#include <QRandomGenerator>

#include <gst/app/gstappsink.h>
#include <gst/gst.h>
#include <gst/video/video.h>

#include <algorithm>
#include <cstring>

#include <unistd.h>

using namespace Qt::StringLiterals;

namespace
{
const QString PortalService = u"org.freedesktop.portal.Desktop"_s;
const QString PortalPath = u"/org/freedesktop/portal/desktop"_s;
const QString CameraInterface = u"org.freedesktop.portal.Camera"_s;
const QString RequestInterface = u"org.freedesktop.portal.Request"_s;

// I420 of at most 720p at up to 30 frames per second, square pixels: what a call sends.
const char *const Convert = "videoconvert ! videoscale ! videorate ! "
                            "video/x-raw,format=I420,width=(int)[16,1280],height=(int)[16,720],"
                            "framerate=(fraction)[1/1,30/1],pixel-aspect-ratio=(fraction)1/1 ! "
                            "appsink name=sink max-buffers=2 drop=true sync=false";

void ensureGstreamer()
{
    if (!gst_is_initialized())
        gst_init(nullptr, nullptr);
}

QString valueText(const GstStructure *s, const char *field)
{
    const GValue *v = s ? gst_structure_get_value(s, field) : nullptr;
    if (!v)
        return {};
    if (G_VALUE_HOLDS_STRING(v))
        return QString::fromUtf8(g_value_get_string(v));
    gchar *text = gst_value_serialize(v);
    const QString result = QString::fromUtf8(text);
    g_free(text);
    return result;
}
}

CameraCapture::CameraCapture(QObject *parent)
    : QObject(parent)
    , m_orientation(new DeviceOrientation(this))
{
    const QByteArray source = qgetenv("SIGMO_CAMERA_SOURCE");
    if (source == "test") {
        m_source = Source::Test;
        m_devices = {{u"Test front"_s, {}, true}, {u"Test back"_s, {}, false}};
        m_count = 2;
    } else if (source == "none") {
        m_source = Source::None;
    }
}

CameraCapture::~CameraCapture()
{
    stop();
    if (m_fd >= 0)
        ::close(m_fd);
}

int CameraCapture::frameRotation(int mountRotation, bool front, int deviceRotation)
{
    // libcamera counts the mounting anticlockwise; Android's sensor orientation is the clockwise correction.
    const int sensor = (360 - mountRotation % 360) % 360;
    // A front camera looks the other way: turning the device turns its picture the other way round.
    return front ? (sensor - deviceRotation + 360) % 360 : (sensor + deviceRotation) % 360;
}

bool CameraCapture::front() const
{
    return m_current < m_devices.size() ? m_devices.at(m_current).front : true;
}

void CameraCapture::setCount(int count)
{
    if (count == m_count)
        return;
    m_count = count;
    Q_EMIT changed();
}

void CameraCapture::setFrameHandler(FrameHandler handler)
{
    std::lock_guard lock(m_handlerMutex);
    m_handler = std::move(handler);
}

void CameraCapture::refresh()
{
    if (m_source != Source::Portal || m_fd >= 0)
        return;
    auto msg = QDBusMessage::createMethodCall(PortalService, PortalPath, u"org.freedesktop.DBus.Properties"_s, u"Get"_s);
    msg << CameraInterface << u"IsCameraPresent"_s;
    auto *watcher = new QDBusPendingCallWatcher(QDBusConnection::sessionBus().asyncCall(msg, 5000), this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this, [this](QDBusPendingCallWatcher *w) {
        w->deleteLater();
        QDBusPendingReply<QDBusVariant> reply = *w;
        const bool present = !reply.isError() && reply.value().variant().toBool();
        if (reply.isError())
            qCInfo(lcCall) << "no camera portal:" << reply.error().name();
        if (m_fd < 0)
            setCount(present ? std::max(1, int(m_devices.size())) : 0);
    });
}

void CameraCapture::start()
{
    m_wanted = true;
    if (m_pipeline || m_source == Source::None)
        return;
    if (m_source == Source::Portal && m_fd < 0) {
        requestAccess();
        return;
    }
    launch();
}

void CameraCapture::stop()
{
    m_wanted = false;
    if (!m_pipeline)
        return;
    // Waits for the streaming thread: no frame handler runs after this.
    gst_element_set_state(m_pipeline, GST_STATE_NULL);
    gst_object_unref(m_pipeline);
    m_pipeline = nullptr;
    m_orientation->setActive(false);
    qCInfo(lcCall) << "camera stopped";
    Q_EMIT changed();
}

void CameraCapture::switchCamera()
{
    if (m_devices.size() < 2)
        return;
    m_current = (m_current + 1) % int(m_devices.size());
    qCInfo(lcCall) << "camera switched, front:" << front();
    if (m_pipeline) {
        stop();
        start();
    } else {
        Q_EMIT changed();
    }
}

void CameraCapture::requestAccess()
{
    if (m_requesting)
        return;
    m_requesting = true;
    QDBusConnection bus = QDBusConnection::sessionBus();
    // The portal answers on a request object whose path follows from our name and the token; listen before asking.
    const QString token = u"sigmo%1"_s.arg(QRandomGenerator::global()->generate());
    const QString sender = bus.baseService().mid(1).replace(u'.', u'_');
    m_request = u"/org/freedesktop/portal/desktop/request/%1/%2"_s.arg(sender, token);
    bus.connect(PortalService, m_request, RequestInterface, u"Response"_s, this, SLOT(onAccessResponse(uint, QVariantMap)));
    auto msg = QDBusMessage::createMethodCall(PortalService, PortalPath, CameraInterface, u"AccessCamera"_s);
    msg << QVariantMap{{u"handle_token"_s, token}};
    auto *watcher = new QDBusPendingCallWatcher(bus.asyncCall(msg, 5000), this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this, [this](QDBusPendingCallWatcher *w) {
        w->deleteLater();
        if (w->isError()) {
            m_requesting = false;
            stopListening();
            fail(u"camera portal refused: "_s + w->error().message());
        }
    });
}

void CameraCapture::stopListening()
{
    QDBusConnection::sessionBus().disconnect(PortalService, std::exchange(m_request, QString()), RequestInterface, u"Response"_s,
                                             this, SLOT(onAccessResponse(uint, QVariantMap)));
}

void CameraCapture::onAccessResponse(uint response, const QVariantMap &)
{
    m_requesting = false;
    stopListening();
    if (response != 0) {
        fail(u"camera access not granted (%1)"_s.arg(response));
        return;
    }
    openRemote();
}

void CameraCapture::openRemote()
{
    auto msg = QDBusMessage::createMethodCall(PortalService, PortalPath, CameraInterface, u"OpenPipeWireRemote"_s);
    msg << QVariantMap();
    auto *watcher = new QDBusPendingCallWatcher(QDBusConnection::sessionBus().asyncCall(msg, 5000), this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this, [this](QDBusPendingCallWatcher *w) {
        w->deleteLater();
        QDBusPendingReply<QDBusUnixFileDescriptor> reply = *w;
        if (reply.isError() || !reply.value().isValid()) {
            fail(u"no PipeWire connection for the camera: "_s + reply.error().message());
            return;
        }
        m_fd = ::dup(reply.value().fileDescriptor());
        enumerate();
        if (m_wanted)
            launch();
    });
}

void CameraCapture::enumerate()
{
    ensureGstreamer();
    QList<Device> devices;
    if (GstDeviceProvider *provider = gst_device_provider_factory_get_by_name("pipewiredeviceprovider")) {
        g_object_set(provider, "fd", m_fd, nullptr);
        if (gst_device_provider_start(provider)) {
            GList *list = gst_device_provider_get_devices(provider);
            for (GList *l = list; l; l = l->next) {
                GstDevice *device = GST_DEVICE(l->data);
                if (!gst_device_has_classes(device, "Video/Source"))
                    continue;
                GstStructure *props = gst_device_get_properties(device);
                gchar *name = gst_device_get_display_name(device);
                const QString serial = valueText(props, "object.serial");
                // The provider can report a node more than once.
                const bool known = !serial.isEmpty()
                    && std::any_of(devices.cbegin(), devices.cend(), [&serial](const Device &d) { return d.target == serial; });
                if (!known)
                    devices.append({QString::fromUtf8(name), serial, valueText(props, "api.libcamera.location") == "front"_L1,
                                    valueText(props, "api.libcamera.rotation").toInt()});
                g_free(name);
                if (props)
                    gst_structure_free(props);
            }
            g_list_free_full(list, gst_object_unref);
            gst_device_provider_stop(provider);
        }
        gst_object_unref(provider);
    }
    if (devices.isEmpty())
        devices.append({u"Camera"_s, {}, true});
    // Video calls begin with the camera facing the user.
    std::stable_sort(devices.begin(), devices.end(), [](const Device &a, const Device &b) {
        return a.front && !b.front;
    });
    m_devices = devices;
    m_current = 0;
    qCInfo(lcCall) << "cameras:" << m_devices.size();
    setCount(int(m_devices.size()));
    Q_EMIT changed();
}

void CameraCapture::launch()
{
    if (m_pipeline || m_devices.isEmpty())
        return;
    ensureGstreamer();
    const Device &device = m_devices.at(std::min<int>(m_current, int(m_devices.size()) - 1));
    QString description;
    if (m_source == Source::Test) {
        description = u"videotestsrc is-live=true pattern=%1 ! video/x-raw,width=640,height=480,framerate=15/1 ! "_s
                          .arg(device.front ? u"ball"_s : u"smpte"_s);
    } else {
        description = u"pipewiresrc name=camera fd=%1 always-copy=true"_s.arg(m_fd);
        if (!device.target.isEmpty())
            description += u" target-object=%1"_s.arg(device.target);
        // Raw video only: PipeWire classes the stream by the formats it accepts, and with any format (decodebin) it is
        // no video stream, so the session manager links no camera to it. At most the size a call sends: a camera
        // offers its full sensor size first, and scaling that down on the CPU leaves a few frames per second.
        description += u" ! video/x-raw,width=(int)[16,1280],height=(int)[16,720] ! "_s;
    }
    description += QString::fromLatin1(Convert);
    GError *error = nullptr;
    GstElement *pipeline = gst_parse_launch(description.toUtf8().constData(), &error);
    if (error) {
        const QString message = QString::fromUtf8(error->message);
        g_error_free(error);
        if (pipeline)
            gst_object_unref(pipeline);
        fail(u"camera pipeline: "_s + message);
        return;
    }
    if (GstElement *camera = gst_bin_get_by_name(GST_BIN(pipeline), "camera")) {
        // The format the camera delivers, once per negotiation.
        GstPad *pad = gst_element_get_static_pad(camera, "src");
        gst_pad_add_probe(
            pad, GST_PAD_PROBE_TYPE_EVENT_DOWNSTREAM,
            [](GstPad *, GstPadProbeInfo *info, gpointer) {
                GstEvent *event = GST_PAD_PROBE_INFO_EVENT(info);
                if (GST_EVENT_TYPE(event) == GST_EVENT_CAPS) {
                    GstCaps *caps = nullptr;
                    gst_event_parse_caps(event, &caps);
                    gchar *text = gst_caps_to_string(caps);
                    qCInfo(lcCall) << "camera delivers" << text;
                    g_free(text);
                }
                return GST_PAD_PROBE_OK;
            },
            nullptr, nullptr);
        gst_object_unref(pad);
        gst_object_unref(camera);
    }
    GstElement *sink = gst_bin_get_by_name(GST_BIN(pipeline), "sink");
    GstAppSinkCallbacks callbacks{};
    callbacks.new_sample = [](GstAppSink *appSink, gpointer self) {
        static_cast<CameraCapture *>(self)->deliver(GST_ELEMENT(appSink));
        return GST_FLOW_OK;
    };
    gst_app_sink_set_callbacks(GST_APP_SINK(sink), &callbacks, this, nullptr);
    gst_object_unref(sink);
    // Errors come on the streaming threads; the pipeline is ended in the Qt thread, if it is still the current one.
    struct BusContext {
        CameraCapture *capture;
        quint64 generation;
    };
    const quint64 generation = ++m_generation;
    GstBus *bus = gst_element_get_bus(pipeline);
    gst_bus_set_sync_handler(
        bus,
        [](GstBus *, GstMessage *message, gpointer data) {
            if (GST_MESSAGE_TYPE(message) == GST_MESSAGE_ERROR) {
                GError *err = nullptr;
                gst_message_parse_error(message, &err, nullptr);
                const QString text = err ? QString::fromUtf8(err->message) : QString();
                if (err)
                    g_error_free(err);
                const auto *context = static_cast<const BusContext *>(data);
                CameraCapture *capture = context->capture;
                const quint64 generation = context->generation;
                QMetaObject::invokeMethod(
                    capture,
                    [capture, generation, text] {
                        if (capture->m_pipeline && capture->m_generation == generation)
                            capture->fail(u"camera: "_s + text);
                    },
                    Qt::QueuedConnection);
            }
            return GST_BUS_DROP;
        },
        new BusContext{this, generation}, [](gpointer data) { delete static_cast<BusContext *>(data); });
    gst_object_unref(bus);
    m_mountRotation = device.rotation;
    m_front = device.front;
    if (gst_element_set_state(pipeline, GST_STATE_PLAYING) == GST_STATE_CHANGE_FAILURE) {
        gst_element_set_state(pipeline, GST_STATE_NULL);
        gst_object_unref(pipeline);
        fail(u"camera did not start"_s);
        return;
    }
    m_orientation->setActive(true);
    m_pipeline = pipeline;
    qCInfo(lcCall) << "camera started, front:" << device.front << "mounted at" << device.rotation;
    Q_EMIT changed();
}

void CameraCapture::deliver(GstElement *sink)
{
    GstSample *sample = gst_app_sink_pull_sample(GST_APP_SINK(sink));
    if (!sample)
        return;
    GstVideoInfo info;
    GstVideoFrame frame;
    if (gst_video_info_from_caps(&info, gst_sample_get_caps(sample))
        && gst_video_frame_map(&frame, &info, gst_sample_get_buffer(sample), GST_MAP_READ)) {
        const int width = GST_VIDEO_FRAME_WIDTH(&frame);
        const int height = GST_VIDEO_FRAME_HEIGHT(&frame);
        const int chromaWidth = (width + 1) / 2;
        const int chromaHeight = (height + 1) / 2;
        // Packed planes, as the call library takes them.
        m_buffer.resize(qsizetype(width) * height + 2 * qsizetype(chromaWidth) * chromaHeight);
        uchar *out = reinterpret_cast<uchar *>(m_buffer.data());
        const int widths[3] = {width, chromaWidth, chromaWidth};
        const int heights[3] = {height, chromaHeight, chromaHeight};
        for (int plane = 0; plane < 3; ++plane) {
            const auto *in = static_cast<const uchar *>(GST_VIDEO_FRAME_PLANE_DATA(&frame, plane));
            const int stride = GST_VIDEO_FRAME_PLANE_STRIDE(&frame, plane);
            for (int row = 0; row < heights[plane]; ++row) {
                std::memcpy(out, in + qsizetype(row) * stride, size_t(widths[plane]));
                out += widths[plane];
            }
        }
        gst_video_frame_unmap(&frame);
        std::lock_guard lock(m_handlerMutex);
        const int rotation = frameRotation(m_mountRotation, m_front, m_orientation->degrees());
        if (m_handler)
            m_handler(reinterpret_cast<const uchar *>(m_buffer.constData()), m_buffer.size(), width, height, rotation);
    }
    gst_sample_unref(sample);
}

void CameraCapture::fail(const QString &message)
{
    qCWarning(lcCall) << message;
    stop();
    Q_EMIT failed(message);
}

// SPDX-License-Identifier: AGPL-3.0-or-later
#include "RustCore.h"

#include "sigmo/event_sink.h"
#include "sigmo_core/lib.h"

#include <QJsonArray>
#include <QJsonDocument>
#include <QLoggingCategory>
#include <QMetaObject>

#include "log/Log.h"
#include "log/LogCategories.h"

#include <mutex>

using namespace Qt::StringLiterals;

// Lets the core thread reach the RustCore object as long as it exists. The core thread can outlive RustCore when
// shutdown() runs into its time limit, so the pointer is cleared under the mutex before RustCore goes away.
struct RustCore::Relay {
    std::mutex mutex;
    RustCore *target = nullptr;
};

struct RustCore::Handle {
    rust::Box<sigmo::ffi::CoreHandle> core;
};

namespace
{
class Sink : public sigmo::ffi::EventSink
{
public:
    explicit Sink(std::shared_ptr<RustCore::Relay> relay)
        : m_relay(std::move(relay))
    {
    }

    void deliver(rust::Str json) const override
    {
        QByteArray copy(json.data(), qsizetype(json.size()));
        std::lock_guard lock(m_relay->mutex);
        if (RustCore *target = m_relay->target) {
            QMetaObject::invokeMethod(
                target,
                [target, copy = std::move(copy)] {
                    target->handleEvent(copy);
                },
                Qt::QueuedConnection);
        }
    }

private:
    std::shared_ptr<RustCore::Relay> m_relay;
};

class QtLogSink : public sigmo::ffi::LogSink
{
public:
    void write(std::uint8_t level, rust::Str target, rust::Str message) const override
    {
        Log::writeRust(level, QString::fromUtf8(target.data(), qsizetype(target.size())),
                       QString::fromUtf8(message.data(), qsizetype(message.size())));
    }
};

QByteArray toJson(const QJsonObject &o)
{
    return QJsonDocument(o).toJson(QJsonDocument::Compact);
}
}

void RustCore::initLogging()
{
    const QByteArray filter = Log::rustFilter(Log::level()).toUtf8();
    sigmo::ffi::sigmo_log_init(std::make_unique<QtLogSink>(), rust::Str(filter.constData(), size_t(filter.size())));
    Log::setRustFilterHook([](const QString &f) {
        const QByteArray utf8 = f.toUtf8();
        sigmo::ffi::sigmo_log_set_filter(rust::Str(utf8.constData(), size_t(utf8.size())));
    });
}

RustCore::RustCore(QObject *parent)
    : CoreBackend(parent)
    , m_relay(std::make_shared<Relay>())
{
    m_relay->target = this;
}

RustCore::~RustCore()
{
    stopCore();
    std::lock_guard lock(m_relay->mutex);
    m_relay->target = nullptr;
}

QString RustCore::start(const QString &dataDir, const QString &dbKey)
{
    const QByteArray dir = dataDir.toUtf8();
    const QByteArray key = dbKey.toUtf8();
    return launch([&] {
        return std::make_unique<Handle>(Handle{sigmo::ffi::sigmo_core_start(rust::Str(dir.constData(), dir.size()),
                                                                            rust::Str(key.constData(), key.size()),
                                                                            std::make_unique<Sink>(m_relay))});
    });
}

QString RustCore::startDemo(const QString &dataDir, const QJsonObject &options)
{
    const QByteArray dir = dataDir.toUtf8();
    const QByteArray json = toJson(options);
    return launch([&] {
        return std::make_unique<Handle>(Handle{sigmo::ffi::sigmo_core_start_demo(rust::Str(dir.constData(), dir.size()),
                                                                                 rust::Str(json.constData(), json.size()),
                                                                                 std::make_unique<Sink>(m_relay))});
    });
}

QString RustCore::launch(const std::function<std::unique_ptr<Handle>()> &open)
{
    if (m_handle && !m_stopping) {
        return {};
    }
    if (m_handle && !stopCore()) {
        return u"core_running: the previous core has not ended yet"_s;
    }
    try {
        m_handle = open();
    } catch (const rust::Error &e) {
        qCWarning(lcCore) << "core start failed:" << e.what();
        return QString::fromUtf8(e.what());
    }
    return {};
}

bool RustCore::isRunning() const
{
    return m_handle && !m_stopping;
}

qint64 RustCore::sendCommand(const QJsonObject &cmd)
{
    if (!isRunning()) {
        // Every command gets its result, also without a core (key or database error, during a restart). The ids
        // are far above the core's own, so they cannot be mistaken for one of its results.
        const qint64 id = m_localId++;
        failLater(id, cmd.value(u"cmd").toString(), u"core_stopped"_s);
        return id;
    }
    const QByteArray json = toJson(cmd);
    return qint64(m_handle->core->command(rust::Str(json.constData(), json.size())));
}

QJsonValue RustCore::runQuery(const QJsonObject &q)
{
    if (!isRunning()) {
        return {};
    }
    const QByteArray json = toJson(q);
    const rust::String answer = m_handle->core->query(rust::Str(json.constData(), json.size()));
    // QJsonDocument only takes objects and arrays at the top level; wrap the answer so that null, strings and
    // numbers parse as well.
    QByteArray wrapped = QByteArrayLiteral("{\"v\":");
    wrapped.append(answer.data(), qsizetype(answer.size()));
    wrapped.append('}');
    QJsonParseError error;
    const QJsonDocument doc = QJsonDocument::fromJson(wrapped, &error);
    if (error.error != QJsonParseError::NoError) {
        qCWarning(lcCore) << "query answer is no JSON:" << q.value(u"q").toString() << error.errorString();
        return {};
    }
    const QJsonValue value = doc.object().value(u"v");
    // Failed queries answer {"error": "..."}; callers expect null for "nothing there".
    if (value.isObject()) {
        const QJsonObject o = value.toObject();
        if (o.size() == 1 && o.contains(u"error")) {
            qCWarning(lcCore) << "query failed:" << q.value(u"q").toString() << o.value(u"error").toString();
            return QJsonValue(QJsonValue::Null);
        }
    }
    return value;
}

bool RustCore::stopCore()
{
    if (!m_handle) {
        return true;
    }
    if (!m_handle->core->shutdown()) {
        qCWarning(lcCore) << "core did not stop in time";
        m_stopping = true;
        return false;
    }
    m_handle.reset();
    m_stopping = false;
    return true;
}

void RustCore::handleEvent(const QByteArray &json)
{
    QJsonParseError error;
    const QJsonObject event = QJsonDocument::fromJson(json, &error).object();
    if (error.error != QJsonParseError::NoError) {
        qCWarning(lcCore) << "event is no JSON:" << error.errorString();
        return;
    }
    deliver(event);
}

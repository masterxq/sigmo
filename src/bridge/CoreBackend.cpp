// SPDX-License-Identifier: AGPL-3.0-or-later
#include "CoreBackend.h"

#include "log/LogCategories.h"

#include <QMetaObject>
#include <QTimer>

using namespace Qt::StringLiterals;

namespace
{
// Queries on the main thread longer than this are reported: the UI stands still meanwhile.
constexpr qint64 SlowQueryMs = 100;
constexpr int TimeoutCheckMs = 250;
}

CoreBackend::CoreBackend(QObject *parent)
    : QObject(parent)
    , m_timeoutTimer(new QTimer(this))
{
    m_timeoutTimer->setInterval(TimeoutCheckMs);
    connect(m_timeoutTimer, &QTimer::timeout, this, &CoreBackend::checkTimeouts);
}

CoreBackend::~CoreBackend() = default;

qint64 CoreBackend::timeoutFor(const QString &cmd)
{
    // Waits for the user to scan the code on the other phone; ends with cancel_linking or the server's timeout.
    if (cmd == "link_secondary"_L1) {
        return 0;
    }
    // Large files on a slow link.
    if (cmd == "attachment_download"_L1) {
        return 10 * 60'000;
    }
    // Several server round trips (session, captcha, code, account setup).
    if (cmd == "register_primary"_L1 || cmd == "confirm_code"_L1 || cmd == "group_create"_L1) {
        return 2 * 60'000;
    }
    return 60'000;
}

qint64 CoreBackend::command(const QJsonObject &cmd)
{
    const QString name = cmd.value(u"cmd").toString();
    const qint64 id = sendCommand(cmd);
    Pending p;
    p.cmd = name;
    p.started.start();
    p.timeoutMs = m_timeoutOverride > 0 ? m_timeoutOverride : timeoutFor(name);
    m_pending.insert(id, p);
    qCDebug(lcCore) << "command" << id << name;
    if (!m_timeoutTimer->isActive()) {
        m_timeoutTimer->start();
    }
    Q_EMIT busyCommandsChanged();
    return id;
}

QJsonValue CoreBackend::query(const QJsonObject &q)
{
    QElapsedTimer t;
    t.start();
    const QJsonValue answer = runQuery(q);
    const qint64 ms = t.elapsed();
    if (ms >= SlowQueryMs) {
        qCWarning(lcCore) << "slow query" << q.value(u"q").toString() << ms << "ms";
    } else {
        qCDebug(lcTrace) << "query" << q.value(u"q").toString() << ms << "ms";
    }
    return answer;
}

bool CoreBackend::shutdown()
{
    const bool stopped = stopCore();
    // No result follows from the core for commands still in flight.
    const QList<qint64> ids = m_pending.keys();
    for (qint64 id : ids) {
        const QString cmd = m_pending.value(id).cmd;
        QJsonObject r{{u"ev"_s, u"result"_s}, {u"id"_s, id}, {u"ok"_s, false}, {u"error"_s, u"core_stopped"_s}, {u"cmd"_s, cmd}};
        finishPending(id, r);
        Q_EMIT event(u"result"_s, r);
    }
    return stopped;
}

QStringList CoreBackend::busyCommands() const
{
    QStringList names;
    for (const Pending &p : m_pending) {
        names.append(p.cmd);
    }
    names.sort();
    return names;
}

void CoreBackend::deliver(const QJsonObject &ev)
{
    const QString type = ev.value(u"ev").toString();
    if (type == "result"_L1) {
        const qint64 id = ev.value(u"id").toInteger();
        if (!m_pending.contains(id)) {
            // Already ended by its time limit (or a result for an id never sent).
            qCInfo(lcCore) << "late result for command" << id << ev.value(u"cmd").toString() << "ignored";
            return;
        }
        QJsonObject r = ev;
        if (!r.contains(u"cmd")) {
            r.insert(u"cmd"_s, m_pending.value(id).cmd);
        }
        finishPending(id, r);
        Q_EMIT event(type, r);
        return;
    }
    qCDebug(lcTrace) << "event" << type;
    Q_EMIT event(type, ev);
}

void CoreBackend::failLater(qint64 id, const QString &cmd, const QString &error)
{
    QJsonObject r{{u"ev"_s, u"result"_s}, {u"id"_s, id}, {u"ok"_s, false}, {u"error"_s, error}};
    if (!cmd.isEmpty()) {
        r.insert(u"cmd"_s, cmd);
    }
    QMetaObject::invokeMethod(this, [this, r] { deliver(r); }, Qt::QueuedConnection);
}

void CoreBackend::finishPending(qint64 id, const QJsonObject &result)
{
    const Pending p = m_pending.take(id);
    const qint64 ms = p.started.isValid() ? p.started.elapsed() : -1;
    if (result.value(u"ok").toBool()) {
        qCDebug(lcCore) << "command" << id << p.cmd << "ok after" << ms << "ms";
    } else {
        qCInfo(lcCore) << "command" << id << p.cmd << "failed after" << ms << "ms:" << result.value(u"error").toString();
    }
    if (m_pending.isEmpty()) {
        m_timeoutTimer->stop();
    }
    Q_EMIT busyCommandsChanged();
}

void CoreBackend::checkTimeouts()
{
    QList<qint64> expired;
    for (auto it = m_pending.cbegin(); it != m_pending.cend(); ++it) {
        if (it->timeoutMs > 0 && it->started.elapsed() >= it->timeoutMs) {
            expired.append(it.key());
        }
    }
    for (qint64 id : expired) {
        const QString cmd = m_pending.value(id).cmd;
        qCWarning(lcCore) << "command" << id << cmd << "timed out";
        QJsonObject r{{u"ev"_s, u"result"_s}, {u"id"_s, id}, {u"ok"_s, false}, {u"error"_s, u"timeout"_s}, {u"cmd"_s, cmd}};
        finishPending(id, r);
        Q_EMIT event(u"result"_s, r);
    }
}

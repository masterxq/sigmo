// SPDX-License-Identifier: AGPL-3.0-or-later
#include "LullRuns.h"

#include "log/LogCategories.h"

using namespace Qt::StringLiterals;

namespace
{
Lull::Options initialOptions()
{
    Lull::Options options;
    options.name = u"Sigmo"_s;
    options.network = Lull::Options::Network::Required;
    return options;
}
}

LullRuns::LullRuns(QObject *parent)
    : RunControl(parent)
    , m_options(initialOptions())
    , m_client(new Lull::Client(m_options, this))
{
    connect(m_client, &Lull::Client::run, this, &LullRuns::onRun);
    connect(m_client, &Lull::Client::managedChanged, this, &RunControl::changed);
    connect(m_client, &Lull::Client::grantChanged, this, &RunControl::changed);
}

bool LullRuns::managed() const
{
    return m_client->managed();
}

qint64 LullRuns::intervalMs() const
{
    return managed() ? qint64(m_client->grant().value(u"interval-s"_s).toULongLong()) * 1000 : 0;
}

void LullRuns::request(qint64 intervalMs, bool data)
{
    const quint64 seconds = quint64(std::max<qint64>(intervalMs, 0) / 1000);
    if (seconds == m_options.intervalS && data == m_options.packets) {
        return;
    }
    m_options.intervalS = seconds;
    m_options.packets = data;
    m_client->setOptions(m_options);
}

void LullRuns::done(quint64 run)
{
    const auto it = m_runs.constFind(run);
    if (it != m_runs.cend()) {
        m_client->done(*it);
        m_runs.erase(it);
    }
}

qint64 LullRuns::extend(quint64 run, qint64 ms)
{
    const auto it = m_runs.constFind(run);
    return it != m_runs.cend() ? m_client->extend(*it, uint(std::max<qint64>(ms, 0))) : 0;
}

void LullRuns::setTime(const QDateTime &at)
{
    if (at == m_time) {
        return;
    }
    m_time = at;
    if (m_exact) {
        m_client->cancelExact(m_exact);
        m_exact = 0;
    }
    if (at.isValid()) {
        m_exact = m_client->scheduleExact(at);
    }
}

void LullRuns::onRun(const Lull::Run &run)
{
    if (run.exactId && run.exactId == m_exact) {
        m_exact = 0;
        m_time = {};
    }
    // Without the service the scheduler plans its own wakeups; the timer of the client is not needed then.
    if (run.fallback && !managed() && run.reason != u"exact"_s) {
        return;
    }
    SyncRun sync;
    sync.id = run.id;
    sync.budgetMs = run.budgetMs;
    if (run.reason == u"packet"_s) {
        sync.reason = SyncRun::Reason::Data;
    } else if (run.reason == u"network-change"_s) {
        sync.reason = SyncRun::Reason::NetworkChange;
    } else if (run.reason == u"exact"_s) {
        sync.reason = SyncRun::Reason::Time;
    }
    qCInfo(lcSync).noquote() << "run from lull:" << run.reason << "budget" << run.budgetMs << "ms";
    m_runs.insert(sync.id, run);
    Q_EMIT this->run(sync);
}

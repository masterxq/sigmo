// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "sync/SyncPorts.h"

#include <QHash>

#include <lullclient.h>

// Background runs from lull (io.github.masterxq.Lull1), the service of the tuxling system that decides when
// applications work while the phone sleeps. Only built with TUXLING. Without the service on the bus nothing is
// managed and the scheduler keeps its own wakeups.
class LullRuns : public RunControl
{
    Q_OBJECT

public:
    explicit LullRuns(QObject *parent = nullptr);

    bool managed() const override;
    qint64 intervalMs() const override;
    void request(qint64 intervalMs, bool data) override;
    void done(quint64 run) override;
    qint64 extend(quint64 run, qint64 ms) override;
    void setTime(const QDateTime &at) override;

private:
    void onRun(const Lull::Run &run);

    Lull::Options m_options;
    Lull::Client *m_client;
    QHash<quint64, Lull::Run> m_runs;
    QDateTime m_time;
    uint m_exact = 0;
};

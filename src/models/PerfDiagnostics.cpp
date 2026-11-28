// SPDX-License-Identifier: AGPL-3.0-or-later
#include "PerfDiagnostics.h"

#include "log/LogCategories.h"

#include <QQmlDebuggingEnabler>

namespace PerfDiagnostics
{
QStringList allowQmlProfiler(const QStringList &args)
{
    if (qEnvironmentVariableIsEmpty("SIGMO_QML_DEBUG"))
        return args;
    QQmlDebuggingEnabler::enableDebugging(false);
    qCInfo(lcPerf) << "QML debugging allowed (SIGMO_QML_DEBUG)";
    QStringList rest;
    for (const QString &a : args) {
        if (!a.startsWith(QLatin1String("-qmljsdebugger")))
            rest << a;
    }
    return rest;
}

bool off(const QString &name)
{
    static const QStringList list = [] {
        const QStringList l = qEnvironmentVariable("SIGMO_PERF_OFF").split(QLatin1Char(','), Qt::SkipEmptyParts);
        if (!l.isEmpty())
            qCInfo(lcPerf) << "turned off for diagnostics (SIGMO_PERF_OFF):" << l;
        return l;
    }();
    return list.contains(name);
}
}

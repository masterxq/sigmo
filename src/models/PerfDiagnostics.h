// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QString>
#include <QStringList>

// Diagnostics for a slow UI on a device, switched by environment variables (nothing changes without them):
//
//   SIGMO_QML_DEBUG=1       lets the QML profiler attach (qmlprofiler -o trace.qtd sigmo); needs the qmltooling
//                           plugins of Qt on the device.
//   SIGMO_PERF_OFF=a,b,...  turns parts of the UI off, to find out by elimination what makes navigation slow; the
//                           names are listed in qml/Main.qml (perfOff).
namespace PerfDiagnostics
{
// With SIGMO_QML_DEBUG: allows QML debugging for engines created afterwards. Returns args without the
// -qmljsdebugger option, which the program's own command line parser does not know.
QStringList allowQmlProfiler(const QStringList &args);

// True if name is listed in SIGMO_PERF_OFF.
bool off(const QString &name);
}

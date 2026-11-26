// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QJsonObject>
#include <QJsonValue>
#include <QObject>

// Abstract access to the messaging core. Implemented by RustCore (the real core, via cxx) and by MockCore
// (canned data for UI work). The protocol is described in docs/schnittstelle.md.
//
// All methods are called from the Qt main thread; event() is always emitted in the main thread.
class CoreBackend : public QObject
{
    Q_OBJECT
public:
    using QObject::QObject;
    ~CoreBackend() override = default;

    // Asynchronous command {"cmd": ...}. Returns the command id; the outcome arrives as event "result".
    virtual qint64 command(const QJsonObject &cmd) = 0;

    // Synchronous read-only query {"q": ...}; answers from the local database without network access.
    virtual QJsonValue query(const QJsonObject &q) = 0;

    // Stops the core; pending outgoing messages stay queued in the database. No events follow. Returns true when
    // the core has ended and nothing writes into its data any more; false when it did not end in time (calling
    // again waits once more).
    virtual bool shutdown() = 0;

Q_SIGNALS:
    // type is the "ev" field, payload the full event object.
    void event(const QString &type, const QJsonObject &payload);
};

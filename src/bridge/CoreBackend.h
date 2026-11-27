// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QElapsedTimer>
#include <QHash>
#include <QJsonObject>
#include <QJsonValue>
#include <QObject>
#include <QStringList>

class QTimer;

// Access to the messaging core. Implemented by RustCore (the real core, via cxx) and by MockCore (canned data for
// UI work). The protocol is described in docs/schnittstelle.md.
//
// This base class is the one place every command passes through, whoever sends it (SigmoApi, Notifier, scheduler):
// it logs commands and queries with their duration, keeps the list of commands in flight, and guarantees that every
// command ends with exactly one "result" event: the core's, a synthetic one with error "timeout" when the core takes
// longer than the command's time limit, or "core_stopped" when the core is stopped while it runs.
//
// All methods are called from the Qt main thread; event() is always emitted in the main thread.
class CoreBackend : public QObject
{
    Q_OBJECT
public:
    explicit CoreBackend(QObject *parent = nullptr);
    ~CoreBackend() override;

    // Asynchronous command {"cmd": ...}. Returns the command id (> 0); the outcome arrives as event "result".
    qint64 command(const QJsonObject &cmd);

    // Synchronous read-only query {"q": ...}; answers from the local database without network access. An undefined
    // value when no core runs, null for "nothing there" and for failed queries.
    QJsonValue query(const QJsonObject &q);

    // Stops the core; pending outgoing messages stay queued in the database. No core events follow; commands in
    // flight end with "core_stopped". Returns true when the core has ended and nothing writes into its data any
    // more; false when it did not end in time (calling again waits once more).
    bool shutdown();

    // Names of the commands in flight (a name appears once per running command).
    QStringList busyCommands() const;

    // Time limit for a command in ms; 0 = none. Defaults: see CoreBackend.cpp.
    static qint64 timeoutFor(const QString &cmd);
    // Replaces the time limit of every command (tests); 0 restores the defaults.
    void setTimeoutOverride(qint64 ms) { m_timeoutOverride = ms; }

Q_SIGNALS:
    // type is the "ev" field, payload the full event object.
    void event(const QString &type, const QJsonObject &payload);
    void busyCommandsChanged();

protected:
    // Hands the command to the core and returns its id. Ids must be unique per backend object.
    virtual qint64 sendCommand(const QJsonObject &cmd) = 0;
    virtual QJsonValue runQuery(const QJsonObject &q) = 0;
    virtual bool stopCore() = 0;

    // Every event of the core goes through here (main thread).
    void deliver(const QJsonObject &event);
    // Answers a command at once without a core (queued, so callers have the id first).
    void failLater(qint64 id, const QString &cmd, const QString &error);

private:
    struct Pending {
        QString cmd;
        QElapsedTimer started;
        qint64 timeoutMs = 0;
    };
    void finishPending(qint64 id, const QJsonObject &result);
    void checkTimeouts();

    QHash<qint64, Pending> m_pending;
    QTimer *m_timeoutTimer;
    qint64 m_timeoutOverride = 0;
};

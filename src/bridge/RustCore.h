// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "bridge/CoreBackend.h"

#include <functional>
#include <memory>

namespace sigmo::ffi
{
struct CoreHandle;
}

// CoreBackend on top of the Rust core (cxx bridge in core/sigmo-ffi).
class RustCore : public CoreBackend
{
    Q_OBJECT
public:
    explicit RustCore(QObject *parent = nullptr);
    ~RustCore() override;

    // Routes the log of the Rust core into the program's log (Log::writeRust) and lets Log::setLevel() change its
    // filter. Call once at start-up, before the first start().
    static void initLogging();

    // Opens the databases in dataDir with the given key and starts the core thread. Returns an empty string on
    // success, otherwise the error; it starts with a code: wrong_key, db_corrupt, storage_full, io, core_running.
    // A core that did not end on shutdown() is stopped first (waiting once more); if it still runs, the error
    // starts with "core_running".
    QString start(const QString &dataDir, const QString &dbKey);
    // Starts the core in demo mode: sample account and data, never the network. dataDir has to be empty or the
    // directory of an earlier demo core. options: state ("registered"/"unregistered"), link_delay_ms, simulate.
    // Returns an empty string on success, otherwise the error.
    QString startDemo(const QString &dataDir, const QJsonObject &options);
    bool isRunning() const;

    // Internal: called in the main thread with one event from the core thread.
    void handleEvent(const QByteArray &json);

    struct Relay;

protected:
    qint64 sendCommand(const QJsonObject &cmd) override;
    QJsonValue runQuery(const QJsonObject &q) override;
    bool stopCore() override;

private:
    std::shared_ptr<Relay> m_relay;
    // rust::Box<CoreHandle>, kept opaque here so that users of this header do not need the cxx headers.
    struct Handle;
    // Starts a core through open (which throws rust::Error on failure) after a previous one has ended.
    QString launch(const std::function<std::unique_ptr<Handle>()> &open);
    std::unique_ptr<Handle> m_handle;
    // shutdown() ran into its time limit: the handle is kept to wait again, but takes no commands or queries.
    bool m_stopping = false;
    // Ids for results made up while no core runs (2^50 and up: exact in QML numbers, far from the core's ids).
    qint64 m_localId = qint64(1) << 50;
};

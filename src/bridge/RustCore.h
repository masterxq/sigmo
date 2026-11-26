// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "bridge/CoreBackend.h"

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

    // Opens the databases in dataDir with the given key and starts the core thread. Returns an empty string on
    // success, otherwise the error (for example a wrong key).
    // A core that did not end on shutdown() is stopped first (waiting once more); if it still runs, the error
    // starts with "core_running".
    QString start(const QString &dataDir, const QString &dbKey);
    bool isRunning() const;

    qint64 command(const QJsonObject &cmd) override;
    QJsonValue query(const QJsonObject &q) override;
    bool shutdown() override;

    // Internal: called in the main thread with one event from the core thread.
    void handleEvent(const QByteArray &json);

    struct Relay;

private:
    std::shared_ptr<Relay> m_relay;
    // rust::Box<CoreHandle>, kept opaque here so that users of this header do not need the cxx headers.
    struct Handle;
    std::unique_ptr<Handle> m_handle;
    // shutdown() ran into its time limit: the handle is kept to wait again, but takes no commands or queries.
    bool m_stopping = false;
    // Ids for results made up while no core runs (2^50 and up: exact in QML numbers, far from the core's ids).
    qint64 m_localId = qint64(1) << 50;
};

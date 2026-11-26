// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>
#include <QPointer>

#include <functional>

class DatabaseKey;

// Brings the core up: reads the database key (wallet or key file), opens the databases and starts the core.
// Failures are kept apart: a key that cannot be read (wallet locked, prompt cancelled, no answer) can be retried
// without touching any data; only a database that does not open with its key offers to start over.
class CoreBoot : public QObject
{
    Q_OBJECT
public:
    enum class State {
        Idle,
        LoadingKey,
        Running,
        KeyFailed, // the key could not be read; retryKey() tries again
        DatabaseFailed, // the databases did not open with the key; resetData() starts over
    };
    Q_ENUM(State)

    struct Core {
        // Opens the databases in dataDir with key and starts the core; returns an error text or "" on success.
        std::function<QString(const QString &dataDir, const QString &key)> start;
        // Stops the core; true when it is stopped (nothing may write into dataDir any more).
        std::function<bool()> shutdown;
    };

    CoreBoot(const QString &dataDir, bool useKeychain, Core core, QObject *parent = nullptr);
    ~CoreBoot() override;

    State state() const;
    QString dataDir() const;

    // First start. Ends with coreStarted(), keyFailed() or databaseFailed(); each attempt ends with attemptFinished().
    void start();
    // Reads the key again after keyFailed(). No-op in any other state.
    void retryKey();
    // Starts over after databaseFailed(): stops the core, moves the data directory aside (never deletes it, the
    // name is "<dataDir>.backup-<time>[-n]") and starts with an empty one. When the core does not stop or the
    // directory cannot be moved, nothing else happens and databaseFailed() tells why.
    void resetData();

Q_SIGNALS:
    void coreStarted();
    void keyFailed(const QString &message);
    void databaseFailed(const QString &message);
    // An attempt (start, retry, reset) begins / is over, with whatever result.
    void attemptStarted();
    void attemptFinished();

private:
    void loadKey();
    void onKey(const QString &key);
    void onKeyFailed(const QString &message);
    void setState(State state);
    QString backupPath() const;

    QString m_dataDir;
    bool m_useKeychain;
    Core m_core;
    State m_state = State::Idle;
    QPointer<DatabaseKey> m_key;
};

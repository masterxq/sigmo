// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>
#include <QString>

typedef struct _GCancellable GCancellable;

// Loads the database key from the Secret Service (org.freedesktop.secrets: ksecretd, gnome-keyring, oo7, KeePassXC)
// via libsecret, creating a random one on first use. Without any Secret Service the key is kept in a file in dataDir
// that only the user can read. A new key is never created while databases exist in dataDir: they could not be
// opened with it.
class DatabaseKey : public QObject
{
    Q_OBJECT
public:
    explicit DatabaseKey(const QString &dataDir, QObject *parent = nullptr);
    ~DatabaseKey() override;

    // Skip the Secret Service and keep the key in a file (development, systems without a wallet).
    void setUseSecretService(bool use);

    // Starts the lookup; emits ready() or failed() exactly once. failed() also follows when the Secret Service does
    // not answer within the timeout (e.g. a wallet password prompt nobody answers).
    void load();

Q_SIGNALS:
    void ready(const QString &key);
    void failed(const QString &message);

private:
    enum class Outcome { Found, NotFound, Stored, NoService, Locked, Error };

    void lookup();
    void onLookup(Outcome outcome, const QString &key, const QString &error);
    void create();
    void onStored(Outcome outcome, const QString &key, const QString &error);
    // The Secret Service is not on the bus: try to start one once, then give up on it.
    void startService(void (DatabaseKey::*retry)());
    void fallbackToFile();
    bool databasesExist() const;
    // Emits failed(reason) and returns true when databases exist.
    bool refuseNewKey(const QString &reason);
    QString keyFilePath() const;

    void finish();

    QString m_dataDir;
    bool m_useSecretService = true;
    bool m_done = false;
    bool m_startTried = false;
    int m_retries = 0;
    // Why the Secret Service could not be reached the last time (logged only when it stays away).
    QString m_lastError;
    GCancellable *m_cancel = nullptr;
};

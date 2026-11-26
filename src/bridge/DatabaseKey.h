// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>
#include <QString>

// Loads the database key from the Secret Service (KWallet/ksecretd via QtKeychain), creating a random one on first
// use. Without any Secret Service the key is kept in a file in dataDir that only the user can read. A new key is
// never created while databases exist in dataDir: they could not be opened with it.
class DatabaseKey : public QObject
{
    Q_OBJECT
public:
    explicit DatabaseKey(const QString &dataDir, QObject *parent = nullptr);

    // Skip the Secret Service and keep the key in a file (development, systems without a wallet).
    void setUseKeychain(bool use);

    // Starts the lookup; emits ready() or failed() exactly once. failed() also follows when the Secret Service does
    // not answer within the timeout (e.g. a wallet password prompt nobody answers).
    void load();

Q_SIGNALS:
    void ready(const QString &key);
    void failed(const QString &message);

private:
    void create();
    void fallbackToFile();
    bool databasesExist() const;
    // Emits failed(reason) and returns true when databases exist.
    bool refuseNewKey(const QString &reason);
    QString keyFilePath() const;

    void finish();

    QString m_dataDir;
    bool m_useKeychain = true;
    bool m_done = false;
};

// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>
#include <QString>

// Loads the database key from the Secret Service (KWallet/ksecretd via QtKeychain), creating a random one on first
// use. Without any Secret Service the key is kept in a file in dataDir that only the user can read.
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
    QString keyFilePath() const;

    void finish();

    QString m_dataDir;
    bool m_useKeychain = true;
    bool m_done = false;
};

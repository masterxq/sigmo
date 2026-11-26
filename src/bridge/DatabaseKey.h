// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>
#include <QString>

// Loads the database key from the Secret Service (KWallet/ksecretd via QtKeychain), creating a random one on first
// use. The key never touches the disk in clear text.
class DatabaseKey : public QObject
{
    Q_OBJECT
public:
    explicit DatabaseKey(QObject *parent = nullptr);

    // Starts the lookup; emits ready() or failed() exactly once.
    void load();

Q_SIGNALS:
    void ready(const QString &key);
    void failed(const QString &message);

private:
    void create();
};

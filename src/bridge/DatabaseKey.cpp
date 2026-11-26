// SPDX-License-Identifier: AGPL-3.0-or-later
#include "DatabaseKey.h"

#include <QRandomGenerator>
#include <qt6keychain/keychain.h>

namespace
{
const QString kService = QStringLiteral("org.sigmo.Sigmo");
const QString kEntry = QStringLiteral("database-key");
}

DatabaseKey::DatabaseKey(QObject *parent)
    : QObject(parent)
{
}

void DatabaseKey::load()
{
    auto *job = new QKeychain::ReadPasswordJob(kService, this);
    job->setKey(kEntry);
    job->setAutoDelete(true);
    connect(job, &QKeychain::Job::finished, this, [this, job] {
        if (job->error() == QKeychain::NoError && !job->textData().isEmpty()) {
            Q_EMIT ready(job->textData());
        } else if (job->error() == QKeychain::EntryNotFound) {
            create();
        } else {
            Q_EMIT failed(job->errorString());
        }
    });
    job->start();
}

void DatabaseKey::create()
{
    QByteArray raw(32, Qt::Uninitialized);
    QRandomGenerator::system()->fillRange(reinterpret_cast<quint32 *>(raw.data()), raw.size() / sizeof(quint32));
    const QString key = QString::fromLatin1(raw.toHex());

    auto *job = new QKeychain::WritePasswordJob(kService, this);
    job->setKey(kEntry);
    job->setTextData(key);
    job->setAutoDelete(true);
    connect(job, &QKeychain::Job::finished, this, [this, job, key] {
        if (job->error() == QKeychain::NoError) {
            Q_EMIT ready(key);
        } else {
            Q_EMIT failed(job->errorString());
        }
    });
    job->start();
}

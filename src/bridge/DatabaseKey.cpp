// SPDX-License-Identifier: AGPL-3.0-or-later
#include "DatabaseKey.h"

#include <QDir>
#include <QFile>
#include <QLoggingCategory>
#include <QRandomGenerator>
#include <QTimer>
#include <qt6keychain/keychain.h>

Q_LOGGING_CATEGORY(lcKey, "sigmo.key")

namespace
{
const QString kService = QStringLiteral("org.sigmo.Sigmo");
const QString kEntry = QStringLiteral("database-key");
const QString kKeyFile = QStringLiteral("database.key");

QString randomKey()
{
    QByteArray raw(32, Qt::Uninitialized);
    QRandomGenerator::system()->fillRange(reinterpret_cast<quint32 *>(raw.data()), raw.size() / sizeof(quint32));
    return QString::fromLatin1(raw.toHex());
}
}

DatabaseKey::DatabaseKey(const QString &dataDir, QObject *parent)
    : QObject(parent)
    , m_dataDir(dataDir)
{
}

void DatabaseKey::setUseKeychain(bool use)
{
    m_useKeychain = use;
}

QString DatabaseKey::keyFilePath() const
{
    return QDir(m_dataDir).filePath(kKeyFile);
}

void DatabaseKey::load()
{
    // A key file from an earlier start without Secret Service stays authoritative, otherwise the databases
    // encrypted with it could not be opened any more.
    QFile file(keyFilePath());
    if (file.exists()) {
        if (file.open(QIODevice::ReadOnly)) {
            const QString key = QString::fromLatin1(file.readAll().trimmed());
            if (!key.isEmpty()) {
                qCWarning(lcKey) << "using the database key file instead of the Secret Service";
                Q_EMIT ready(key);
                return;
            }
        }
        Q_EMIT failed(file.errorString());
        return;
    }
    if (!m_useKeychain) {
        fallbackToFile();
        return;
    }

    // Once a result is out, late answers are ignored.
    connect(this, &DatabaseKey::ready, this, &DatabaseKey::finish);
    connect(this, &DatabaseKey::failed, this, &DatabaseKey::finish);
    QTimer::singleShot(std::chrono::minutes(2), this, [this] {
        if (!m_done) {
            Q_EMIT failed(tr("The wallet did not answer."));
        }
    });

    auto *job = new QKeychain::ReadPasswordJob(kService, this);
    job->setKey(kEntry);
    job->setAutoDelete(true);
    connect(job, &QKeychain::Job::finished, this, [this, job] {
        switch (job->error()) {
        case QKeychain::NoError:
            if (!job->textData().isEmpty()) {
                Q_EMIT ready(job->textData());
                return;
            }
            [[fallthrough]];
        case QKeychain::EntryNotFound:
            create();
            return;
        case QKeychain::NoBackendAvailable:
        case QKeychain::NotImplemented:
            qCWarning(lcKey) << "no Secret Service:" << job->errorString();
            fallbackToFile();
            return;
        default:
            // Access denied or wallet locked: do not silently create a second key.
            Q_EMIT failed(job->errorString());
        }
    });
    job->start();
}

void DatabaseKey::finish()
{
    m_done = true;
    disconnect(this, nullptr, nullptr, nullptr);
}

void DatabaseKey::create()
{
    const QString key = randomKey();
    auto *job = new QKeychain::WritePasswordJob(kService, this);
    job->setKey(kEntry);
    job->setTextData(key);
    job->setAutoDelete(true);
    connect(job, &QKeychain::Job::finished, this, [this, job, key] {
        if (job->error() == QKeychain::NoError) {
            Q_EMIT ready(key);
        } else if (job->error() == QKeychain::NoBackendAvailable || job->error() == QKeychain::NotImplemented) {
            fallbackToFile();
        } else {
            Q_EMIT failed(job->errorString());
        }
    });
    job->start();
}

void DatabaseKey::fallbackToFile()
{
    // Without any Secret Service the key goes into a file readable only by the user. This protects less than the
    // wallet (anyone with access to the user's files can read the databases) but keeps the client usable.
    QDir().mkpath(m_dataDir);
    QFile file(keyFilePath());
    if (!file.open(QIODevice::WriteOnly | QIODevice::NewOnly)) {
        Q_EMIT failed(file.errorString());
        return;
    }
    file.setPermissions(QFileDevice::ReadOwner | QFileDevice::WriteOwner);
    const QString key = randomKey();
    file.write(key.toLatin1());
    file.close();
    qCWarning(lcKey) << "database key stored in" << file.fileName();
    Q_EMIT ready(key);
}

// SPDX-License-Identifier: AGPL-3.0-or-later
#include "DatabaseKey.h"

#include <KLocalizedString>
#include <QDir>
#include <QFile>
#include <QLoggingCategory>
#include <QRandomGenerator>
#include <QSaveFile>
#include <QTimer>
#include <qt6keychain/keychain.h>

#include <cerrno>
#include <cstring>
#include <fcntl.h>
#include <unistd.h>

Q_LOGGING_CATEGORY(lcKey, "sigmo.key")

namespace
{
const QString kService = QStringLiteral("org.sigmo.Sigmo");
const QString kEntry = QStringLiteral("database-key");
const QString kKeyFile = QStringLiteral("database.key");
// Databases the key protects; when one exists, a new key would lock it out for good.
const QStringList kDatabases = {QStringLiteral("sigmo.db"), QStringLiteral("presage.db")};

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

bool DatabaseKey::databasesExist() const
{
    const QDir dir(m_dataDir);
    for (const QString &db : kDatabases) {
        if (dir.exists(db)) {
            return true;
        }
    }
    return false;
}

bool DatabaseKey::refuseNewKey(const QString &reason)
{
    if (!databasesExist()) {
        return false;
    }
    qCWarning(lcKey) << "not creating a new database key, databases exist";
    Q_EMIT failed(reason);
    return true;
}

void DatabaseKey::load()
{
    // A key file from an earlier start without Secret Service stays authoritative, otherwise the databases
    // encrypted with it could not be opened any more.
    QFile file(keyFilePath());
    if (file.exists()) {
        if (!file.open(QIODevice::ReadOnly)) {
            Q_EMIT failed(i18n("The key file %1 cannot be read: %2", file.fileName(), file.errorString()));
            return;
        }
        const QString key = QString::fromLatin1(file.readAll().trimmed());
        if (key.isEmpty()) {
            Q_EMIT failed(i18n("The key file %1 is empty.", file.fileName()));
            return;
        }
        qCWarning(lcKey) << "using the database key file instead of the Secret Service";
        Q_EMIT ready(key);
        return;
    }
    if (!m_useKeychain) {
        if (refuseNewKey(i18n("The messages on this device are protected by a key in the wallet. Start Sigmo without --no-keychain."))) {
            return;
        }
        fallbackToFile();
        return;
    }

    // Once a result is out, late answers are ignored.
    connect(this, &DatabaseKey::ready, this, &DatabaseKey::finish);
    connect(this, &DatabaseKey::failed, this, &DatabaseKey::finish);
    QTimer::singleShot(std::chrono::minutes(2), this, [this] {
        if (!m_done) {
            Q_EMIT failed(i18n("The wallet did not answer."));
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
            // A missing entry with existing databases means the wallet was replaced or reset; a new key would
            // not open them.
            if (refuseNewKey(i18n("The wallet has no key for the existing messages."))) {
                return;
            }
            create();
            return;
        case QKeychain::NoBackendAvailable:
        case QKeychain::NotImplemented:
            qCWarning(lcKey) << "no Secret Service:" << job->errorString();
            if (refuseNewKey(i18n("No wallet is available: %1", job->errorString()))) {
                return;
            }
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
    if (refuseNewKey(i18n("The wallet has no key for the existing messages."))) {
        return;
    }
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
    if (refuseNewKey(i18n("No wallet is available for the existing messages."))) {
        return;
    }
    // Without any Secret Service the key goes into a file readable only by the user. This protects less than the
    // wallet (anyone with access to the user's files can read the databases) but keeps the client usable.
    // The databases are created with this key right after, so it has to be on disk before ready() is emitted:
    // written to a temporary file, synced, renamed, and the directory synced.
    QDir().mkpath(m_dataDir);
    const QString key = randomKey();
    QSaveFile file(keyFilePath());
    const auto fail = [this, &file](const QString &what) {
        qCWarning(lcKey) << "could not write the database key file:" << what;
        file.cancelWriting();
        Q_EMIT failed(i18n("The key file %1 could not be written: %2", keyFilePath(), what));
    };
    if (!file.open(QIODevice::WriteOnly)) {
        fail(file.errorString());
        return;
    }
    if (!file.setPermissions(QFileDevice::ReadOwner | QFileDevice::WriteOwner)) {
        fail(file.errorString());
        return;
    }
    const QByteArray data = key.toLatin1();
    if (file.write(data) != data.size() || !file.flush()) {
        fail(file.errorString());
        return;
    }
    if (::fsync(file.handle()) != 0) {
        fail(QString::fromLocal8Bit(strerror(errno)));
        return;
    }
    if (!file.commit()) {
        Q_EMIT failed(i18n("The key file %1 could not be written: %2", keyFilePath(), file.errorString()));
        return;
    }
    const int dir = ::open(QFile::encodeName(m_dataDir).constData(), O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (dir >= 0) {
        ::fsync(dir);
        ::close(dir);
    }
    qCWarning(lcKey) << "database key stored in a file, no Secret Service";
    Q_EMIT ready(key);
}

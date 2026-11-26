// SPDX-License-Identifier: AGPL-3.0-or-later
#include "CoreBoot.h"

#include "bridge/DatabaseKey.h"

#include <KLocalizedString>
#include <QDateTime>
#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QLoggingCategory>

#include <cerrno>
#include <cstdio>
#include <cstring>

Q_LOGGING_CATEGORY(lcBoot, "sigmo.boot")

using namespace Qt::StringLiterals;

CoreBoot::CoreBoot(const QString &dataDir, bool useKeychain, Core core, QObject *parent)
    : QObject(parent)
    , m_dataDir(dataDir)
    , m_useKeychain(useKeychain)
    , m_core(std::move(core))
{
}

CoreBoot::~CoreBoot() = default;

CoreBoot::State CoreBoot::state() const
{
    return m_state;
}

QString CoreBoot::dataDir() const
{
    return m_dataDir;
}

void CoreBoot::setState(State state)
{
    if (state != m_state) {
        qCDebug(lcBoot) << "state" << m_state << "->" << state;
        m_state = state;
    }
}

void CoreBoot::start()
{
    if (m_state != State::Idle) {
        return;
    }
    loadKey();
}

void CoreBoot::retryKey()
{
    if (m_state != State::KeyFailed) {
        return;
    }
    qCInfo(lcBoot) << "reading the database key again";
    loadKey();
}

void CoreBoot::loadKey()
{
    setState(State::LoadingKey);
    Q_EMIT attemptStarted();
    QDir().mkpath(m_dataDir);
    if (m_key) {
        m_key->disconnect(this);
        m_key->deleteLater();
    }
    m_key = new DatabaseKey(m_dataDir, this);
    m_key->setUseKeychain(m_useKeychain);
    connect(m_key, &DatabaseKey::ready, this, &CoreBoot::onKey);
    connect(m_key, &DatabaseKey::failed, this, &CoreBoot::onKeyFailed);
    m_key->load();
}

void CoreBoot::onKey(const QString &key)
{
    if (m_key) {
        m_key->disconnect(this);
        m_key->deleteLater();
    }
    const QString error = m_core.start ? m_core.start(m_dataDir, key) : QString();
    if (error.isEmpty()) {
        setState(State::Running);
        Q_EMIT coreStarted();
    } else {
        qCWarning(lcBoot) << "databases did not open:" << error;
        setState(State::DatabaseFailed);
        Q_EMIT databaseFailed(error);
    }
    Q_EMIT attemptFinished();
}

void CoreBoot::onKeyFailed(const QString &message)
{
    if (m_key) {
        m_key->disconnect(this);
        m_key->deleteLater();
    }
    qCWarning(lcBoot) << "database key unavailable:" << message;
    setState(State::KeyFailed);
    Q_EMIT keyFailed(message);
    Q_EMIT attemptFinished();
}

QString CoreBoot::backupPath() const
{
    const QString base = m_dataDir + u".backup-"_s + QDateTime::currentDateTime().toString(u"yyyyMMdd-HHmmss"_s);
    QString path = base;
    for (int n = 2; QFileInfo::exists(path); ++n) {
        path = base + u'-' + QString::number(n);
    }
    return path;
}

void CoreBoot::resetData()
{
    if (m_state != State::DatabaseFailed) {
        return;
    }
    const auto refuse = [this](const QString &message) {
        qCWarning(lcBoot) << "data reset refused:" << message;
        Q_EMIT databaseFailed(message);
        Q_EMIT attemptFinished();
    };
    // Nothing may write into the directory while it is moved, and nothing may come up in the old one afterwards.
    if (m_core.shutdown && !m_core.shutdown()) {
        refuse(i18n("Sigmo is still closing the old data. Please try again in a moment."));
        return;
    }
    if (QFileInfo::exists(m_dataDir)) {
        const QString backup = backupPath();
        if (::rename(QFile::encodeName(m_dataDir).constData(), QFile::encodeName(backup).constData()) != 0) {
            const QString reason = QString::fromLocal8Bit(strerror(errno));
            refuse(i18n("The old data could not be moved aside to %1: %2", backup, reason));
            return;
        }
        qCInfo(lcBoot) << "data reset, old data kept in" << backup;
    }
    loadKey();
}

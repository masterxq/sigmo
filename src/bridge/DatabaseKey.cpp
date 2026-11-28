// SPDX-License-Identifier: AGPL-3.0-or-later
#include "DatabaseKey.h"

// GLib names a struct member "signals"; keep Qt's macro away from it.
#pragma push_macro("signals")
#undef signals
#include <libsecret/secret.h>
#pragma pop_macro("signals")

#include <KLocalizedString>
#include <QAbstractEventDispatcher>
#include <QDBusConnection>
#include <QDBusConnectionInterface>
#include <QDBusPendingCallWatcher>
#include <QDir>
#include <QFile>
#include <QLoggingCategory>
#include <QPointer>
#include <QRandomGenerator>
#include <QSaveFile>
#include <QTimer>

#include <cerrno>
#include <cstring>
#include <memory>
#include <fcntl.h>
#include <unistd.h>

#include "log/LogCategories.h"

namespace
{
const QString kKeyFile = QStringLiteral("database.key");
// Databases the key protects; when one exists, a new key would lock it out for good.
const QStringList kDatabases = {QStringLiteral("sigmo.db"), QStringLiteral("presage.db")};
// ksecretd (KWallet >= 6.18) owns org.freedesktop.secrets but ships no activation file for it, only for this name.
const QString kKsecretd = QStringLiteral("org.kde.secretservicecompat");
constexpr int kServiceRetries = 10;

const SecretSchema *schema()
{
    static const SecretSchema s = [] {
        SecretSchema v{};
        v.name = "org.sigmo.Sigmo";
        v.flags = SECRET_SCHEMA_NONE;
        v.attributes[0] = {"entry", SECRET_SCHEMA_ATTRIBUTE_STRING};
        return v;
    }();
    return &s;
}
constexpr const char *kEntry = "database-key";

QString randomKey()
{
    QByteArray raw(32, Qt::Uninitialized);
    QRandomGenerator::system()->fillRange(reinterpret_cast<quint32 *>(raw.data()), raw.size() / sizeof(quint32));
    return QString::fromLatin1(raw.toHex());
}

// libsecret answers on the GLib main context, which Qt's event loop drives on Linux. The object may be gone by
// then (its destructor cancels the call), hence the guard.
struct Call {
    QPointer<DatabaseKey> self;
    QString key;
};

template<typename Outcome>
Outcome classify(const GError *error)
{
    if (g_error_matches(error, G_DBUS_ERROR, G_DBUS_ERROR_SERVICE_UNKNOWN)
        || g_error_matches(error, G_DBUS_ERROR, G_DBUS_ERROR_NAME_HAS_NO_OWNER)
        || g_error_matches(error, G_DBUS_ERROR, G_DBUS_ERROR_SPAWN_SERVICE_NOT_FOUND)) {
        return Outcome::NoService;
    }
    if (g_error_matches(error, SECRET_ERROR, SECRET_ERROR_IS_LOCKED)) {
        return Outcome::Locked;
    }
    return Outcome::Error;
}
}

DatabaseKey::DatabaseKey(const QString &dataDir, QObject *parent)
    : QObject(parent)
    , m_dataDir(dataDir)
{
}

DatabaseKey::~DatabaseKey()
{
    if (m_cancel) {
        g_cancellable_cancel(m_cancel);
        g_object_unref(m_cancel);
    }
}

void DatabaseKey::setUseSecretService(bool use)
{
    m_useSecretService = use;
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
    if (!m_useSecretService) {
        if (refuseNewKey(i18n("The messages on this device are protected by a key in the wallet. Start Sigmo without --no-wallet."))) {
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
    // Without the GLib event loop libsecret would never answer.
    const auto *dispatcher = QAbstractEventDispatcher::instance();
    if (!dispatcher || !dispatcher->inherits("QEventDispatcherGlib")) {
        qCWarning(lcKey) << "the event loop does not run GLib (QT_NO_GLIB?), the Secret Service cannot answer";
        Q_EMIT failed(i18n("The wallet did not answer."));
        return;
    }
    m_cancel = g_cancellable_new();
    lookup();
}

void DatabaseKey::finish()
{
    m_done = true;
    disconnect(this, nullptr, nullptr, nullptr);
    if (m_cancel) {
        g_cancellable_cancel(m_cancel);
    }
}

void DatabaseKey::lookup()
{
    if (m_done) {
        return;
    }
    if (!QDBusConnection::sessionBus().isConnected()) {
        onLookup(Outcome::NoService, {}, QStringLiteral("no session bus"));
        return;
    }
    const auto done = [](GObject *, GAsyncResult *result, gpointer data) {
        std::unique_ptr<Call> call(static_cast<Call *>(data));
        GError *error = nullptr;
        gchar *secret = secret_password_lookup_finish(result, &error);
        if (call->self && !g_error_matches(error, G_IO_ERROR, G_IO_ERROR_CANCELLED)) {
            if (error) {
                call->self->onLookup(classify<Outcome>(error), {}, QString::fromUtf8(error->message));
            } else if (secret && *secret) {
                call->self->onLookup(Outcome::Found, QString::fromUtf8(secret), {});
            } else {
                call->self->onLookup(Outcome::NotFound, {}, {});
            }
        }
        if (secret) {
            secret_password_free(secret);
        }
        g_clear_error(&error);
    };
    secret_password_lookup(schema(), m_cancel, done, new Call{this, {}}, "entry", kEntry, nullptr);
}

void DatabaseKey::onLookup(Outcome outcome, const QString &key, const QString &error)
{
    switch (outcome) {
    case Outcome::Found:
        Q_EMIT ready(key);
        return;
    case Outcome::NotFound:
        // A missing entry with existing databases means the wallet was replaced or reset; a new key would
        // not open them.
        if (refuseNewKey(i18n("The wallet has no key for the existing messages."))) {
            return;
        }
        create();
        return;
    case Outcome::NoService:
        // Normal at login and with ksecretd, which is started on demand: only worth a warning if it stays away.
        qCDebug(lcKey) << "Secret Service not on the bus yet:" << error;
        m_lastError = error;
        startService(&DatabaseKey::lookup);
        return;
    case Outcome::Locked:
    case Outcome::Error:
    case Outcome::Stored:
        // Locked or refused: do not silently create a second key.
        qCWarning(lcKey) << "Secret Service lookup failed:" << error;
        Q_EMIT failed(error);
        return;
    }
}

void DatabaseKey::create()
{
    if (m_done || refuseNewKey(i18n("The wallet has no key for the existing messages."))) {
        return;
    }
    if (!QDBusConnection::sessionBus().isConnected()) {
        onStored(Outcome::NoService, {}, QStringLiteral("no session bus"));
        return;
    }
    const QString key = randomKey();
    const auto done = [](GObject *, GAsyncResult *result, gpointer data) {
        std::unique_ptr<Call> call(static_cast<Call *>(data));
        GError *error = nullptr;
        secret_password_store_finish(result, &error);
        if (call->self && !g_error_matches(error, G_IO_ERROR, G_IO_ERROR_CANCELLED)) {
            if (error) {
                call->self->onStored(classify<Outcome>(error), {}, QString::fromUtf8(error->message));
            } else {
                call->self->onStored(Outcome::Stored, call->key, {});
            }
        }
        g_clear_error(&error);
    };
    secret_password_store(schema(), SECRET_COLLECTION_DEFAULT, "Sigmo database key", key.toLatin1().constData(), m_cancel,
                          done, new Call{this, key}, "entry", kEntry, nullptr);
}

void DatabaseKey::onStored(Outcome outcome, const QString &key, const QString &error)
{
    if (outcome == Outcome::Stored) {
        Q_EMIT ready(key);
    } else if (outcome == Outcome::NoService) {
        qCDebug(lcKey) << "Secret Service not on the bus yet:" << error;
        m_lastError = error;
        startService(&DatabaseKey::create);
    } else {
        qCWarning(lcKey) << "Secret Service store failed:" << error;
        Q_EMIT failed(error);
    }
}

void DatabaseKey::startService(void (DatabaseKey::*retry)())
{
    // At login Sigmo may come up before the Secret Service. Services with an activation file for
    // org.freedesktop.secrets are started by the bus itself; ksecretd is started through its compat name.
    if (!m_startTried) {
        m_startTried = true;
        QDBusConnectionInterface *bus = QDBusConnection::sessionBus().interface();
        if (bus && bus->activatableServiceNames().value().contains(kKsecretd)) {
            qCInfo(lcKey) << "starting ksecretd";
            auto *watcher = new QDBusPendingCallWatcher(bus->asyncCall(QStringLiteral("StartServiceByName"), kKsecretd, 0u), this);
            connect(watcher, &QDBusPendingCallWatcher::finished, this, [this, watcher, retry] {
                watcher->deleteLater();
                m_retries = kServiceRetries;
                (this->*retry)();
            });
            return;
        }
    } else if (m_retries > 0) {
        // The compat name comes up first, org.freedesktop.secrets right after.
        --m_retries;
        QTimer::singleShot(std::chrono::milliseconds(500), this, retry);
        return;
    }
    qCWarning(lcKey) << "no Secret Service:" << m_lastError;
    fallbackToFile();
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

// SPDX-License-Identifier: AGPL-3.0-or-later
// CoreBoot with the key file (no wallet) and a fake core: key errors stay apart from database errors, retrying
// the key and starting over.
#include "CoreBoot.h"
#ifdef SIGMO_WITH_RUST_CORE
#include "bridge/RustCore.h"
#endif

#include <QDir>
#include <QFile>
#include <QJsonObject>
#include <QRegularExpression>
#include <QSignalSpy>
#include <QTemporaryDir>
#include <QTest>

#include <csignal>
#include <sys/resource.h>
#include <unistd.h>

using namespace Qt::StringLiterals;

namespace
{
const QString ValidKey = u"00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"_s;

void writeFile(const QString &path, const QByteArray &content)
{
    QFile f(path);
    QVERIFY(f.open(QIODevice::WriteOnly | QIODevice::Truncate));
    f.write(content);
}

struct FakeCore {
    QStringList keys;
    QString error;
    int shutdowns = 0;
    bool stops = true;

    CoreBoot::Core hooks()
    {
        return {[this](const QString &, const QString &key) {
                    keys << key;
                    return error;
                },
                [this] {
                    ++shutdowns;
                    return stops;
                }};
    }
};
}

// Failures of one kind (CoreBoot::failed with the given state), recorded like a QSignalSpy.
class Failures : public QList<QVariantList>
{
public:
    Failures(CoreBoot *boot, CoreBoot::State state)
    {
        QObject::connect(boot, &CoreBoot::failed, boot, [this, state](CoreBoot::State s, const QString &message) {
            if (s == state)
                append(QVariantList{message});
        });
    }
};

class TestCoreBoot : public QObject
{
    Q_OBJECT

private Q_SLOTS:
#ifdef SIGMO_WITH_RUST_CORE
    // Commands while no core runs get a failed result instead of silence.
    void commandWithoutCore()
    {
        RustCore core;
        QSignalSpy events(&core, &CoreBackend::event);
        const qint64 a = core.command(QJsonObject{{u"cmd"_s, u"link_secondary"_s}});
        const qint64 b = core.command(QJsonObject{{u"cmd"_s, u"devices"_s}});
        QVERIFY(a > 0);
        QVERIFY(b != a);
        QTRY_COMPARE(events.count(), 2);
        const QJsonObject first = events[0][1].toJsonObject();
        QCOMPARE(events[0][0].toString(), u"result"_s);
        QCOMPARE(first.value(u"id").toInteger(), a);
        QCOMPARE(first.value(u"ok").toBool(true), false);
        QCOMPARE(first.value(u"error").toString(), u"core_stopped"_s);
        QCOMPARE(first.value(u"cmd").toString(), u"link_secondary"_s);
        QCOMPARE(events[1][1].toJsonObject().value(u"id").toInteger(), b);
    }
#endif

    // Existing databases never get a new key: not with --no-keychain, not by falling back to a key file.
    void noNewKeyForExistingDatabases_data()
    {
        QTest::addColumn<QString>("database");
        QTest::newRow("timeline") << u"sigmo.db"_s;
        QTest::newRow("protocol") << u"presage.db"_s;
    }
    void noNewKeyForExistingDatabases()
    {
        QFETCH(QString, database);
        QTemporaryDir tmp;
        const QString dir = tmp.filePath(u"sigmo"_s);
        QDir().mkpath(dir);
        writeFile(dir + u'/' + database, "encrypted");
        FakeCore core;
        CoreBoot boot(dir, false, core.hooks());
        Failures key(&boot, CoreBoot::State::KeyFailed);
        boot.start();
        QTRY_COMPARE(key.count(), 1);
        QVERIFY2(key.first().first().toString().contains(u"--no-keychain"_s), qPrintable(key.first().first().toString()));
        QVERIFY(!QFile::exists(dir + u"/database.key"_s));
        QVERIFY(core.keys.isEmpty());
    }

    // First start without wallet: a random key in a file only the user can read, on disk before the core starts.
    void newKeyFile()
    {
        QTemporaryDir tmp;
        const QString dir = tmp.filePath(u"sigmo"_s);
        FakeCore core;
        CoreBoot boot(dir, false, core.hooks());
        QSignalSpy started(&boot, &CoreBoot::coreStarted);
        boot.start();
        QTRY_COMPARE(started.count(), 1);
        QFile file(dir + u"/database.key"_s);
        QVERIFY(file.open(QIODevice::ReadOnly));
        const QString key = QString::fromLatin1(file.readAll());
        QVERIFY(QRegularExpression(u"^[0-9a-f]{64}$"_s).match(key).hasMatch());
        QCOMPARE(core.keys, QStringList{key});
        QCOMPARE(file.permissions() & (QFileDevice::ReadGroup | QFileDevice::ReadOther | QFileDevice::WriteGroup | QFileDevice::WriteOther),
                 QFileDevice::Permissions());
        QCOMPARE(QDir(dir).entryList(QDir::Files), QStringList{u"database.key"_s});
    }

    // The key file cannot be written: no key, no core (it would create databases nobody can open again).
    void keyFileNotWritable()
    {
        if (::geteuid() == 0)
            QSKIP("root ignores directory permissions");
        QTemporaryDir tmp;
        const QString dir = tmp.filePath(u"sigmo"_s);
        QDir().mkpath(dir);
        QFile::setPermissions(dir, QFileDevice::ReadOwner | QFileDevice::ExeOwner);
        FakeCore core;
        CoreBoot boot(dir, false, core.hooks());
        Failures key(&boot, CoreBoot::State::KeyFailed);
        boot.start();
        QTRY_COMPARE(key.count(), 1);
        QVERIFY(core.keys.isEmpty());
        QFile::setPermissions(dir, QFileDevice::ReadOwner | QFileDevice::WriteOwner | QFileDevice::ExeOwner);
        QCOMPARE(QDir(dir).entryList(QDir::Files), QStringList());
    }

    // Writing the key file fails half way (here: file size limit, on a phone: full disk). The core must not start
    // with a key that is not on disk.
    void keyFileWriteFails()
    {
        QTemporaryDir tmp;
        const QString dir = tmp.filePath(u"sigmo"_s);
        FakeCore core;
        CoreBoot boot(dir, false, core.hooks());
        Failures key(&boot, CoreBoot::State::KeyFailed);
        QSignalSpy finished(&boot, &CoreBoot::attemptFinished);
        struct rlimit old;
        ::getrlimit(RLIMIT_FSIZE, &old);
        struct rlimit small = old;
        small.rlim_cur = 16;
        const auto previous = ::signal(SIGXFSZ, SIG_IGN);
        ::setrlimit(RLIMIT_FSIZE, &small);
        boot.start();
        ::setrlimit(RLIMIT_FSIZE, &old);
        ::signal(SIGXFSZ, previous);
        QTRY_COMPARE(finished.count(), 1);
        QCOMPARE(key.count(), 1);
        QVERIFY(core.keys.isEmpty());
        QVERIFY(!QFile::exists(dir + u"/database.key"_s));
    }

    // A key that cannot be read is a key error; the databases are not touched and nothing offers a reset.
    void keyErrorIsNoDatabaseError()
    {
        QTemporaryDir tmp;
        const QString dir = tmp.filePath(u"sigmo"_s);
        QDir().mkpath(dir);
        writeFile(dir + u"/database.key"_s, QByteArray());
        FakeCore core;
        CoreBoot boot(dir, false, core.hooks());
        Failures key(&boot, CoreBoot::State::KeyFailed);
        Failures db(&boot, CoreBoot::State::DatabaseFailed);
        QSignalSpy finished(&boot, &CoreBoot::attemptFinished);
        boot.start();
        QTRY_COMPARE(finished.count(), 1);
        QCOMPARE(key.count(), 1);
        QCOMPARE(db.count(), 0);
        QVERIFY(core.keys.isEmpty());
        QCOMPARE(boot.state(), CoreBoot::State::KeyFailed);

        // Starting over is not possible from here.
        boot.resetData();
        QCOMPARE(boot.state(), CoreBoot::State::KeyFailed);
        QVERIFY(QFile::exists(dir + u"/database.key"_s));
        QCOMPARE(core.shutdowns, 0);

        // Retrying reads the key again.
        writeFile(dir + u"/database.key"_s, ValidKey.toLatin1());
        QSignalSpy started(&boot, &CoreBoot::coreStarted);
        boot.retry();
        QTRY_COMPARE(started.count(), 1);
        QCOMPARE(core.keys, QStringList{ValidKey});
        QCOMPARE(boot.state(), CoreBoot::State::Running);
    }

    // The core does not open the databases with the key: database error, retrying the key does nothing.
    void databaseError()
    {
        QTemporaryDir tmp;
        const QString dir = tmp.filePath(u"sigmo"_s);
        QDir().mkpath(dir);
        writeFile(dir + u"/database.key"_s, ValidKey.toLatin1());
        FakeCore core;
        core.error = u"wrong_key: file is not a database"_s;
        CoreBoot boot(dir, false, core.hooks());
        Failures key(&boot, CoreBoot::State::KeyFailed);
        Failures db(&boot, CoreBoot::State::DatabaseFailed);
        boot.start();
        QTRY_COMPARE(db.count(), 1);
        QCOMPARE(db.first().first().toString(), core.error);
        QCOMPARE(key.count(), 0);
        QCOMPARE(boot.state(), CoreBoot::State::DatabaseFailed);
        boot.retry();
        QCOMPARE(core.keys.size(), 1);
    }

    // Other start errors (storage full) leave the data alone and can be retried; no reset is offered.
    void startErrorIsRetried()
    {
        QTemporaryDir tmp;
        const QString dir = tmp.filePath(u"sigmo"_s);
        QDir().mkpath(dir);
        writeFile(dir + u"/database.key"_s, ValidKey.toLatin1());
        FakeCore core;
        core.error = u"storage_full: database or disk is full"_s;
        CoreBoot boot(dir, false, core.hooks());
        Failures start(&boot, CoreBoot::State::StartFailed);
        Failures db(&boot, CoreBoot::State::DatabaseFailed);
        boot.start();
        QTRY_COMPARE(start.count(), 1);
        QCOMPARE(db.count(), 0);
        QCOMPARE(boot.error(), core.error);
        boot.resetData();
        QCOMPARE(core.shutdowns, 0);
        core.error.clear();
        QSignalSpy started(&boot, &CoreBoot::coreStarted);
        boot.retry();
        QTRY_COMPARE(started.count(), 1);
        QCOMPARE(boot.state(), CoreBoot::State::Running);
        QCOMPARE(CoreBoot::classify(u"db_corrupt: malformed"_s), CoreBoot::State::DatabaseFailed);
        QCOMPARE(CoreBoot::classify(u"io: permission denied"_s), CoreBoot::State::StartFailed);
    }

    // Starting over twice within a second keeps both old directories, each under its own name.
    void resetKeepsEveryBackup()
    {
        QTemporaryDir tmp;
        const QString dir = tmp.filePath(u"sigmo"_s);
        FakeCore core;
        core.error = u"wrong_key: file is not a database"_s;
        CoreBoot boot(dir, false, core.hooks());
        Failures db(&boot, CoreBoot::State::DatabaseFailed);
        boot.start();
        QTRY_COMPARE(db.count(), 1);
        writeFile(dir + u"/sigmo.db"_s, "first");

        boot.resetData();
        QTRY_COMPARE(db.count(), 2);
        QCOMPARE(core.shutdowns, 1);
        QCOMPARE(core.keys.size(), 2);
        writeFile(dir + u"/sigmo.db"_s, "second");
        boot.resetData();
        QTRY_COMPARE(db.count(), 3);
        QCOMPARE(core.keys.size(), 3);

        const QStringList backups = QDir(tmp.path()).entryList({u"sigmo.backup-*"_s}, QDir::Dirs);
        QCOMPARE(backups.size(), 2);
        QStringList contents;
        for (const QString &b : backups) {
            QFile f(tmp.filePath(b + u"/sigmo.db"_s));
            QVERIFY(f.open(QIODevice::ReadOnly));
            contents << QString::fromLatin1(f.readAll());
        }
        contents.sort();
        QCOMPARE(contents, (QStringList{u"first"_s, u"second"_s}));
        // The fresh directory got a fresh key, not one of the old ones.
        QVERIFY(QFile::exists(dir + u"/database.key"_s));
    }

    // The directory cannot be moved: no silent start in the old one, the error says why.
    void resetMoveFails()
    {
        if (::geteuid() == 0)
            QSKIP("root ignores directory permissions");
        QTemporaryDir tmp;
        const QString parent = tmp.filePath(u"home"_s);
        const QString dir = parent + u"/sigmo"_s;
        FakeCore core;
        core.error = u"wrong_key: file is not a database"_s;
        CoreBoot boot(dir, false, core.hooks());
        Failures db(&boot, CoreBoot::State::DatabaseFailed);
        boot.start();
        QTRY_COMPARE(db.count(), 1);
        QFile::setPermissions(parent, QFileDevice::ReadOwner | QFileDevice::ExeOwner);
        boot.resetData();
        QFile::setPermissions(parent, QFileDevice::ReadOwner | QFileDevice::WriteOwner | QFileDevice::ExeOwner);
        QTRY_COMPARE(db.count(), 2);
        QVERIFY2(db.last().first().toString().contains(u"moved aside"_s), qPrintable(db.last().first().toString()));
        QCOMPARE(core.keys.size(), 1);
        QCOMPARE(boot.state(), CoreBoot::State::DatabaseFailed);
        QVERIFY(QFile::exists(dir + u"/database.key"_s));
    }

    // The core does not end in time: the directory stays where it is.
    void resetWhileCoreRuns()
    {
        QTemporaryDir tmp;
        const QString dir = tmp.filePath(u"sigmo"_s);
        FakeCore core;
        core.error = u"wrong_key: file is not a database"_s;
        core.stops = false;
        CoreBoot boot(dir, false, core.hooks());
        Failures db(&boot, CoreBoot::State::DatabaseFailed);
        boot.start();
        QTRY_COMPARE(db.count(), 1);
        boot.resetData();
        QTRY_COMPARE(db.count(), 2);
        QCOMPARE(core.shutdowns, 1);
        QCOMPARE(core.keys.size(), 1);
        QVERIFY(QDir(tmp.path()).entryList({u"sigmo.backup-*"_s}, QDir::Dirs).isEmpty());
        // Once it has ended, starting over works.
        core.stops = true;
        boot.resetData();
        QTRY_COMPARE(core.keys.size(), 2);
        QCOMPARE(QDir(tmp.path()).entryList({u"sigmo.backup-*"_s}, QDir::Dirs).size(), 1);
    }
};

QTEST_GUILESS_MAIN(TestCoreBoot)
#include "test_coreboot.moc"

// SPDX-License-Identifier: AGPL-3.0-or-later
// CoreBoot with the key file (no wallet) and a fake core: key errors stay apart from database errors, retrying
// the key and starting over.
#include "CoreBoot.h"

#include <QDir>
#include <QFile>
#include <QSignalSpy>
#include <QTemporaryDir>
#include <QTest>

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

class TestCoreBoot : public QObject
{
    Q_OBJECT

private Q_SLOTS:
    // A key that cannot be read is a key error; the databases are not touched and nothing offers a reset.
    void keyErrorIsNoDatabaseError()
    {
        QTemporaryDir tmp;
        const QString dir = tmp.filePath(u"sigmo"_s);
        QDir().mkpath(dir);
        writeFile(dir + u"/database.key"_s, QByteArray());
        FakeCore core;
        CoreBoot boot(dir, false, core.hooks());
        QSignalSpy key(&boot, &CoreBoot::keyFailed);
        QSignalSpy db(&boot, &CoreBoot::databaseFailed);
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
        boot.retryKey();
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
        core.error = u"file is not a database"_s;
        CoreBoot boot(dir, false, core.hooks());
        QSignalSpy key(&boot, &CoreBoot::keyFailed);
        QSignalSpy db(&boot, &CoreBoot::databaseFailed);
        boot.start();
        QTRY_COMPARE(db.count(), 1);
        QCOMPARE(db.first().first().toString(), core.error);
        QCOMPARE(key.count(), 0);
        QCOMPARE(boot.state(), CoreBoot::State::DatabaseFailed);
        boot.retryKey();
        QCOMPARE(core.keys.size(), 1);
    }
};

QTEST_GUILESS_MAIN(TestCoreBoot)
#include "test_coreboot.moc"

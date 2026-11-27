// SPDX-License-Identifier: AGPL-3.0-or-later
// One log stream: identifiers, numbers and paths never reach the log in clear; levels switch the categories; the
// file stays within its size limit.
#include "log/Log.h"
#include "log/LogCategories.h"

#include <QFile>
#include <QStandardPaths>
#include <QTemporaryDir>
#include <QTest>

using namespace Qt::StringLiterals;

class TestLog : public QObject
{
    Q_OBJECT

private Q_SLOTS:
    void initTestCase()
    {
        QStandardPaths::setTestModeEnabled(true);
        Log::setSalt(QByteArrayLiteral("test-salt"));
    }

    void anonymizesIdentifiers()
    {
        const QString aci = u"0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"_s;
        const QString group = QString(64, u'a');
        const QString plain = u"0f1e2d3c4b5a69788796a5b4c3d2e1f0"_s;
        const QString in = u"thread c:%1 group g:%2 number +4915112345678 file /home/user/.local/share/sigmo/x.db n:self https://example.org/a/b id %3"_s
                               .arg(aci, group, plain);
        const QString out = Log::anonymize(in);
        QVERIFY2(!out.contains(aci), qPrintable(out));
        QVERIFY(!out.contains(group));
        QVERIFY(!out.contains(plain));
        QVERIFY(out.contains(u"<id:"_s));
        QVERIFY(!out.contains(u"4915112345678"_s));
        QVERIFY(!out.contains(u"/home/user"_s));
        QVERIFY(out.contains(u"c:<aci:"_s));
        QVERIFY(out.contains(u"g:<grp:"_s));
        QVERIFY(out.contains(u"<tel:"_s));
        QVERIFY(out.contains(u"<path>"_s));
        // Not paths: thread id of the note to self, URLs.
        QVERIFY(out.contains(u"n:self"_s));
        QVERIFY(out.contains(u"https://example.org/a/b"_s));
        // Same value, same pseudonym (case does not matter); different value, different pseudonym.
        QCOMPARE(Log::anonymize(aci), Log::anonymize(aci.toUpper()));
        QVERIFY(Log::anonymize(aci) != Log::anonymize(u"1f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"_s));
    }

    void levelsSwitchCategories()
    {
        Log::setLevel(Log::Level::Quiet);
        QVERIFY(!lcSync().isInfoEnabled());
        QVERIFY(lcSync().isWarningEnabled());
        Log::setLevel(Log::Level::Normal);
        QVERIFY(lcSync().isInfoEnabled());
        QVERIFY(!lcSync().isDebugEnabled());
        QVERIFY(!lcTrace().isDebugEnabled());
        Log::setLevel(Log::Level::Debug);
        QVERIFY(lcSync().isDebugEnabled());
        QVERIFY(!lcTrace().isDebugEnabled());
        Log::setLevel(Log::Level::Trace);
        QVERIFY(lcTrace().isDebugEnabled());
        QCOMPARE(Log::levelFromString(Log::levelName(Log::Level::Debug)), Log::Level::Debug);
        QCOMPARE(Log::levelFromString(u"bogus"_s), Log::Level::Normal);
    }

    void rustHookFollowsLevel()
    {
        QString filter;
        Log::setRustFilterHook([&filter](const QString &f) { filter = f; });
        QCOMPARE(filter, Log::rustFilter(Log::level()));
        Log::setLevel(Log::Level::Quiet);
        QCOMPARE(filter, Log::rustFilter(Log::Level::Quiet));
        Log::setRustFilterHook({});
    }

    void fileIsLimitedAndAnonymized()
    {
        Log::install();
        Log::setLevel(Log::Level::Normal);
        QFile::remove(Log::filePath());
        QFile::remove(Log::filePath() + u".1"_s);
        Log::setFileEnabled(true);
        const QString line = u"number +4915112345678 "_s + QString(200, u'x');
        for (int i = 0; i < 6000; ++i) {
            qCInfo(lcSync) << line;
        }
        Log::writeRust(2, u"sigmo_core::receive"_s, u"sender=0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"_s);
        Log::setFileEnabled(false);
        const qint64 size = QFileInfo(Log::filePath()).size();
        QVERIFY(size > 0);
        QVERIFY(size <= Log::MaxFileBytes);
        QVERIFY(QFileInfo(Log::filePath() + u".1"_s).size() <= Log::MaxFileBytes);

        QTemporaryDir dir;
        const QString exported = dir.filePath(u"export.log"_s);
        QVERIFY(Log::exportTo(exported));
        QFile f(exported);
        QVERIFY(f.open(QIODevice::ReadOnly));
        const QByteArray all = f.readAll();
        QVERIFY(!all.contains("4915112345678"));
        QVERIFY(!all.contains("0f1e2d3c-4b5a"));
        QVERIFY(all.contains(" W rust: sigmo_core::receive: sender=<aci:"));
        QVERIFY(all.contains(" I sigmo.sync: "));
    }
};

QTEST_GUILESS_MAIN(TestLog)
#include "test_log.moc"

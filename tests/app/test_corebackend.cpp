// SPDX-License-Identifier: AGPL-3.0-or-later
// CoreBackend: every command ends with exactly one result (core, time limit or stop), the busy list follows.
#include "bridge/CoreBackend.h"

#include <QSignalSpy>
#include <QTest>

using namespace Qt::StringLiterals;

namespace
{
class ScriptedCore : public CoreBackend
{
public:
    using CoreBackend::CoreBackend;
    void answer(qint64 id, bool ok, const QString &error = {})
    {
        QJsonObject r{{u"ev"_s, u"result"_s}, {u"id"_s, id}, {u"ok"_s, ok}};
        if (!error.isEmpty()) {
            r.insert(u"error"_s, error);
        }
        deliver(r);
    }
    void raw(const QString &type)
    {
        deliver(QJsonObject{{u"ev"_s, type}});
    }

protected:
    qint64 sendCommand(const QJsonObject &) override
    {
        return ++m_next;
    }
    QJsonValue runQuery(const QJsonObject &) override
    {
        return QJsonValue(42);
    }
    bool stopCore() override
    {
        return true;
    }

private:
    qint64 m_next = 0;
};
}

class TestCoreBackend : public QObject
{
    Q_OBJECT

private Q_SLOTS:
    void resultCarriesCommandName()
    {
        ScriptedCore core;
        QSignalSpy events(&core, &CoreBackend::event);
        const qint64 id = core.command(QJsonObject{{u"cmd"_s, u"react"_s}});
        QCOMPARE(core.busyCommands(), QStringList{u"react"_s});
        core.answer(id, false, u"not_found"_s);
        QCOMPARE(events.count(), 1);
        const QJsonObject r = events[0][1].toJsonObject();
        QCOMPARE(r.value(u"cmd").toString(), u"react"_s);
        QCOMPARE(r.value(u"error").toString(), u"not_found"_s);
        QVERIFY(core.busyCommands().isEmpty());
    }

    void timeoutEndsCommandOnce()
    {
        ScriptedCore core;
        core.setTimeoutOverride(100);
        QSignalSpy events(&core, &CoreBackend::event);
        const qint64 id = core.command(QJsonObject{{u"cmd"_s, u"devices"_s}});
        QTRY_COMPARE_WITH_TIMEOUT(events.count(), 1, 3000);
        QCOMPARE(events[0][1].toJsonObject().value(u"error").toString(), u"timeout"_s);
        // The core's late answer is dropped.
        core.answer(id, true);
        QCOMPARE(events.count(), 1);
        QVERIFY(core.busyCommands().isEmpty());
    }

    void shutdownEndsCommandsInFlight()
    {
        ScriptedCore core;
        QSignalSpy events(&core, &CoreBackend::event);
        core.command(QJsonObject{{u"cmd"_s, u"send"_s}});
        core.command(QJsonObject{{u"cmd"_s, u"mark_read"_s}});
        QVERIFY(core.shutdown());
        QCOMPARE(events.count(), 2);
        for (const auto &e : events) {
            QCOMPARE(e[1].toJsonObject().value(u"error").toString(), u"core_stopped"_s);
        }
        QVERIFY(core.busyCommands().isEmpty());
    }

    void otherEventsPassThrough()
    {
        ScriptedCore core;
        QSignalSpy events(&core, &CoreBackend::event);
        core.raw(u"queue_empty"_s);
        QCOMPARE(events.count(), 1);
        QCOMPARE(events[0][0].toString(), u"queue_empty"_s);
        QCOMPARE(core.query(QJsonObject{{u"q"_s, u"x"_s}}).toInt(), 42);
    }

    void linkingHasNoTimeLimit()
    {
        QCOMPARE(CoreBackend::timeoutFor(u"link_secondary"_s), 0);
        QVERIFY(CoreBackend::timeoutFor(u"send"_s) > 0);
    }
};

QTEST_GUILESS_MAIN(TestCoreBackend)
#include "test_corebackend.moc"

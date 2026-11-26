// SPDX-License-Identifier: AGPL-3.0-or-later
// Model behaviour against MockCore: paging, live updates, grouping, thread ordering.
#include "ContactModel.h"
#include "MessageModel.h"
#include "MockCore.h"
#include "SigmoApi.h"
#include "SigmoModels.h"
#include "ThreadListModel.h"

#include <QJsonArray>
#include <QSignalSpy>
#include <QTest>

class TestModels : public QObject
{
    Q_OBJECT

    MockCore *core = nullptr;
    QString hike, mia;

    QString threadByTitle(const QString &title)
    {
        for (const auto &t : core->query({{QStringLiteral("q"), QStringLiteral("threads")}}).toArray())
            if (t.toObject().value(QStringLiteral("title")).toString().startsWith(title))
                return t.toObject().value(QStringLiteral("id")).toString();
        return {};
    }

private Q_SLOTS:
    void initTestCase()
    {
        core = new MockCore(MockCore::StartState::Registered, this);
        SigmoModels::initialize(core);
        hike = threadByTitle(QStringLiteral("Wandergruppe"));
        mia = threadByTitle(QStringLiteral("Mia"));
        QVERIFY(!hike.isEmpty());
        QVERIFY(!mia.isEmpty());
        QVERIFY(SigmoModels::api()->registered());
        QVERIFY(SigmoModels::api()->unreadTotal() > 0);
    }

    void threadsSortedByActivity()
    {
        ThreadListModel model;
        QVERIFY(model.rowCount() > 3);
        for (int i = 1; i < model.rowCount(); ++i)
            QVERIFY(model.index(i - 1).data(ThreadListModel::LastTimestampRole).toLongLong()
                    >= model.index(i).data(ThreadListModel::LastTimestampRole).toLongLong());
        QVERIFY(model.otherCount() > 0); // archived threads exist
    }

    void paging()
    {
        MessageModel model;
        model.setProperty("pageSize", 20);
        model.setThread(hike);
        QCOMPARE(model.rowCount(), 20);
        QVERIFY(model.hasOlder());
        const qint64 newest = model.index(0).data(MessageModel::TimestampRole).toLongLong();
        model.loadOlder();
        QCOMPARE(model.rowCount(), 40);
        QCOMPARE(model.index(0).data(MessageModel::TimestampRole).toLongLong(), newest);
        // newest first
        QVERIFY(model.index(0).data(MessageModel::TimestampRole).toLongLong() >= model.index(39).data(MessageModel::TimestampRole).toLongLong());
        while (model.hasOlder())
            model.loadOlder();
        QVERIFY(model.index(model.rowCount() - 1).data(MessageModel::ShowDayRole).toBool());
    }

    void sendAndEdit()
    {
        MessageModel model;
        model.setThread(mia);
        const int before = model.rowCount();
        QSignalSpy added(&model, &MessageModel::messageAdded);
        SigmoModels::api()->sendMessage(mia, QStringLiteral("Hallo Test"));
        QCOMPARE(added.count(), 1);
        QCOMPARE(model.rowCount(), before + 1);
        QCOMPARE(model.index(0).data(MessageModel::BodyRole).toString(), QStringLiteral("Hallo Test"));
        QCOMPARE(model.index(0).data(MessageModel::StatusRole).toString(), QStringLiteral("pending"));
        QTRY_COMPARE(model.index(0).data(MessageModel::StatusRole).toString(), QStringLiteral("sent"));
        const qint64 ts = model.index(0).data(MessageModel::TimestampRole).toLongLong();
        SigmoModels::api()->editMessage(mia, ts, QStringLiteral("Hallo Welt"));
        QTRY_COMPARE(model.index(0).data(MessageModel::BodyRole).toString(), QStringLiteral("Hallo Welt"));
        QVERIFY(model.index(0).data(MessageModel::EditedRole).toBool());
        // reaction
        SigmoModels::api()->react(mia, SigmoModels::api()->aci(), ts, QStringLiteral("👍"));
        QTRY_COMPARE(model.index(0).data(MessageModel::ReactionsRole).toList().size(), 1);
        // delete for me removes the row
        SigmoModels::api()->deleteMessage(mia, SigmoModels::api()->aci(), ts, false);
        QTRY_COMPARE(model.rowCount(), before);
    }

    void grouping()
    {
        MessageModel model;
        model.setThread(mia);
        // Mia's two newest messages are two minutes apart: the newer one ends the run, the older one starts it.
        QVERIFY(model.index(0).data(MessageModel::LastOfGroupRole).toBool());
        QVERIFY(!model.index(0).data(MessageModel::FirstOfGroupRole).toBool());
        QVERIFY(model.index(1).data(MessageModel::FirstOfGroupRole).toBool());
        QVERIFY(!model.index(1).data(MessageModel::LastOfGroupRole).toBool());
    }

    void quoteLookup()
    {
        MessageModel model;
        model.setThread(mia);
        int quoted = -1;
        for (int i = 0; i < model.rowCount(); ++i)
            if (model.index(i).data(MessageModel::QuoteRole).isValid())
                quoted = i;
        QVERIFY(quoted >= 0);
        const auto q = model.index(quoted).data(MessageModel::QuoteRole).toMap();
        const int target = model.findMessage(q.value(QStringLiteral("author")).toString(), q.value(QStringLiteral("ts")).toLongLong());
        QVERIFY(target > quoted);
    }

    void threadMovesToTop()
    {
        ThreadListModel model;
        const QString last = model.index(model.rowCount() - 1).data(ThreadListModel::ThreadIdRole).toString();
        SigmoModels::api()->sendMessage(last, QStringLiteral("nach oben"));
        QTRY_COMPARE(model.index(0).data(ThreadListModel::ThreadIdRole).toString(), last);
    }

    void markReadUpdatesUnread()
    {
        QSignalSpy spy(SigmoModels::api(), &SigmoApi::unreadTotalChanged);
        const int before = SigmoModels::api()->unreadTotal();
        MessageModel model;
        model.setThread(hike);
        model.markRead();
        QTRY_VERIFY(SigmoModels::api()->unreadTotal() < before);
    }

    void contactsAndSelection()
    {
        ContactModel model;
        QVERIFY(model.rowCount() > 5);
        const QString aci = model.index(0).data(ContactModel::AciRole).toString();
        model.toggleSelected(aci);
        QCOMPARE(model.selected(), QStringList{aci});
        QVERIFY(model.index(0).data(ContactModel::SelectedRole).toBool());
        model.setFilterText(QStringLiteral("Lena"));
        QCOMPARE(model.rowCount(), 1);
    }

    void groupCreate()
    {
        QSignalSpy finished(SigmoModels::api(), &SigmoApi::commandFinished);
        ContactModel contacts;
        const qint64 id = SigmoModels::api()->createGroup(QStringLiteral("Testgruppe"), {contacts.index(0).data(ContactModel::AciRole).toString()});
        auto resultFor = [&]() -> QList<QVariant> {
            for (const auto &args : std::as_const(finished))
                if (args.at(0).toLongLong() == id)
                    return args;
            return {};
        };
        QTRY_VERIFY(!resultFor().isEmpty());
        QVERIFY(resultFor().at(1).toBool());
        QVERIFY(resultFor().at(3).toMap().value(QStringLiteral("thread")).toString().startsWith(QStringLiteral("g:")));
    }
};

QTEST_MAIN(TestModels)
#include "tst_models.moc"

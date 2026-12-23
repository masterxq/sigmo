// SPDX-License-Identifier: AGPL-3.0-or-later
// Model behaviour in the demo mode: paging, live updates, grouping, thread ordering.
#include "ContactModel.h"
#include "GroupMemberModel.h"
#include "MessageModel.h"
#include "MessageSearchModel.h"
#include "PhoneBookModel.h"
#include "SigmoApi.h"
#include "SigmoModels.h"
#include "ThreadListModel.h"
#include "platform/AddressBook.h"
#include "demo/DemoPhoneBook.h"
#include "demo/DemoSession.h"
#include "platform/ContactDirectory.h"
#include "platform/Settings.h"

#include <QAbstractListModel>
#include <QDateTime>
#include <QImage>
#include <QJsonArray>
#include <QSignalSpy>
#include <QTest>

// A phone book that counts the pictures it is asked for.
class PicturesModel : public QAbstractListModel
{
public:
    mutable int pictures = 0;
    int rowCount(const QModelIndex &parent = {}) const override { return parent.isValid() ? 0 : 200; }
    QVariant data(const QModelIndex &index, int role) const override
    {
        switch (role) {
        case Qt::DisplayRole:
            return QStringLiteral("Person %1").arg(index.row(), 3, 10, QLatin1Char('0'));
        case Qt::UserRole:
            return QStringLiteral("test:/%1").arg(index.row());
        case Qt::UserRole + 4:
            return QStringList{QStringLiteral("+4930%1").arg(5000000 + index.row())};
        case Qt::DecorationRole: {
            ++pictures;
            QImage image(4, 4, QImage::Format_RGB32);
            image.fill(Qt::red);
            return image;
        }
        }
        return {};
    }
};

class TestModels : public QObject
{
    Q_OBJECT

    DemoSession *session = nullptr;
    CoreBackend *core = nullptr;
    QString hike, mia;

    QString threadByTitle(const QString &title) const
    {
        return session->threadByTitle(title);
    }

private Q_SLOTS:
    void initTestCase()
    {
        session = new DemoSession({}, this);
        session->setUpModels();
        core = session->core();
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
        // Events of the core arrive queued, as in the app.
        QTRY_COMPARE(added.count(), 1);
        QCOMPARE(model.rowCount(), before + 1);
        QCOMPARE(model.index(0).data(MessageModel::BodyRole).toString(), QStringLiteral("Hallo Test"));
        // Pending until the (connected) core has sent it; then delivered and read by the demo counterpart.
        const QString status = model.index(0).data(MessageModel::StatusRole).toString();
        QVERIFY2(status == QLatin1String("pending") || status == QLatin1String("sent"), qPrintable(status));
        QTRY_VERIFY(model.index(0).data(MessageModel::StatusRole).toString() != QLatin1String("pending"));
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
        // Mia's two newest text messages are two minutes apart: the newer one ends the run, the older one starts it.
        // System lines (a changed safety number) may come after them.
        int newest = 0;
        while (newest < model.rowCount() && model.index(newest).data(MessageModel::KindRole).toString() != QLatin1String("text"))
            ++newest;
        QVERIFY(newest + 1 < model.rowCount());
        QVERIFY(model.index(newest).data(MessageModel::LastOfGroupRole).toBool());
        QVERIFY(!model.index(newest).data(MessageModel::FirstOfGroupRole).toBool());
        QVERIFY(model.index(newest + 1).data(MessageModel::FirstOfGroupRole).toBool());
        QVERIFY(!model.index(newest + 1).data(MessageModel::LastOfGroupRole).toBool());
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

    // The chat list search: archived chats too; people with a chat in the results are not listed again as contacts,
    // people without one are.
    void searchFindsArchivedChatsAndContacts()
    {
        auto *api = SigmoModels::api();
        ThreadListModel archived;
        archived.setArchived(true);
        QVERIFY(archived.rowCount() > 0);
        const QString archivedId = archived.index(0).data(ThreadListModel::ThreadIdRole).toString();
        ThreadListModel search;
        search.setFilterText(archived.index(0).data(ThreadListModel::TitleRole).toString());
        QVERIFY(search.indexOf(archivedId) >= 0);

        search.setFilterText(QStringLiteral("Mia"));
        QVERIFY(search.contactAcis().contains(api->aciOfThread(mia)));
        ContactModel people;
        people.setFilterText(QStringLiteral("Mia"));
        people.setExcluded(search.contactAcis());
        for (int i = 0; i < people.rowCount(); ++i)
            QVERIFY(people.index(i).data(ContactModel::AciRole).toString() != api->aciOfThread(mia));

        // Clara is only a group member, without a chat of her own.
        search.setFilterText(QStringLiteral("Clara"));
        people.setFilterText(QStringLiteral("Clara"));
        people.setExcluded(search.contactAcis());
        QCOMPARE(people.rowCount(), 1);
        QVERIFY(!api->thread(api->threadForContact(people.index(0).data(ContactModel::AciRole).toString())).contains(QStringLiteral("id")));
    }

    // Message hits of the chat list search: chat, author, the text around the hit, names for mentions.
    void messageSearch()
    {
        MessageSearchModel model;
        model.setFilterText(QStringLiteral("treffpunkt"));
        QTRY_VERIFY(model.rowCount() >= 2);
        QCOMPARE(model.index(0).data(MessageSearchModel::ThreadIdRole).toString(), hike);
        QCOMPARE(model.index(0).data(MessageSearchModel::TitleRole).toString(), SigmoModels::api()->thread(hike).value(QStringLiteral("title")).toString());
        QVERIFY(model.index(0).data(MessageSearchModel::SnippetRole).toString().contains(QStringLiteral("Treffpunkt")));
        QVERIFY(!model.index(0).data(MessageSearchModel::AuthorNameRole).toString().isEmpty());
        QVERIFY(!model.index(0).data(MessageSearchModel::TimeTextRole).toString().isEmpty());
        // Newest first.
        QVERIFY(model.index(0).data(MessageSearchModel::TimestampRole).toLongLong()
                >= model.index(1).data(MessageSearchModel::TimestampRole).toLongLong());
        // One letter finds nothing (nearly every message would match).
        model.setFilterText(QStringLiteral("T"));
        QTRY_COMPARE(model.rowCount(), 0);

        // The part around a hit far into a message.
        const QString text = QStringLiteral("Am Wochenende fahren wir alle zusammen in den Harz und treffen uns dort am Parkplatz");
        const QString cut = MessageSearchModel::excerpt(text, QStringLiteral("parkplatz"));
        QVERIFY(cut.startsWith(QStringLiteral("…")));
        QVERIFY(cut.endsWith(QStringLiteral("Parkplatz")));
        QCOMPARE(MessageSearchModel::excerpt(QStringLiteral("Treffpunkt\num 8"), QStringLiteral("um")), QStringLiteral("Treffpunkt um 8"));

        // Mentions show names, not U+FFFC (demo data with a mention: "… habt ihr noch Platz im Auto?").
        model.setFilterText(QStringLiteral("Platz im Auto"));
        model.reload();
        if (model.rowCount() == 0)
            QSKIP("demo data without the mention message");
        const QString snippet = model.index(0).data(MessageSearchModel::SnippetRole).toString();
        QVERIFY2(!snippet.contains(QChar(0xfffc)) && snippet.contains(QStringLiteral("Schulz")), qPrintable(snippet));
    }

    // Mentions show names (also in snippets), styles move along, polls take votes.
    void mentionsStylesAndPolls()
    {
        auto *api = SigmoModels::api();
        MessageModel model;
        model.setProperty("pageSize", 100);
        model.setThread(hike);
        int mentionRow = -1, pollRow = -1;
        for (int i = 0; i < model.rowCount(); ++i) {
            if (!model.index(i).data(MessageModel::MentionsRole).toList().isEmpty())
                mentionRow = i;
            if (model.index(i).data(MessageModel::PollRole).isValid() && !model.index(i).data(MessageModel::PollRole).isNull())
                pollRow = i;
        }
        QVERIFY(mentionRow >= 0 && pollRow >= 0);
        const QString body = model.index(mentionRow).data(MessageModel::BodyRole).toString();
        QVERIFY2(!body.contains(QChar(0xfffc)) && body.contains(QStringLiteral("@Ben Schulz")), qPrintable(body));
        for (const auto &v : model.index(mentionRow).data(MessageModel::MentionsRole).toList()) {
            const auto m = v.toMap();
            QVERIFY(body.mid(m.value(QStringLiteral("start")).toInt(), m.value(QStringLiteral("length")).toInt()).startsWith(QLatin1Char('@')));
        }
        // The message for reply and menu carries the names as well.
        QVERIFY(model.get(mentionRow).value(QStringLiteral("body")).toString().contains(QStringLiteral("@Ben")));

        const QString ben = model.index(mentionRow).data(MessageModel::MentionsRole).toList().last().toMap().value(QStringLiteral("aci")).toString();
        const QVariantList mention{QVariantMap{{QStringLiteral("start"), 0}, {QStringLiteral("length"), 1}, {QStringLiteral("aci"), ben}}};
        const QVariantList bold{QVariantMap{{QStringLiteral("start"), 2}, {QStringLiteral("length"), 4}, {QStringLiteral("style"), QStringLiteral("bold")}}};
        const QVariantMap shown = api->displayText(QString(QChar(0xfffc)) + QStringLiteral(" fett"), mention, bold);
        QCOMPARE(shown.value(QStringLiteral("text")).toString(), QStringLiteral("@Ben Schulz fett"));
        QCOMPARE(shown.value(QStringLiteral("styles")).toList().first().toMap().value(QStringLiteral("start")).toInt(), 12);
        QCOMPARE(api->formatSnippet(QString(QChar(0xfffc)) + QStringLiteral(" kommst du?"), {}, mention), QStringLiteral("@Ben Schulz kommst du?"));
        QCOMPARE(api->formatSnippet(QStringLiteral("Wann?"), QStringLiteral("poll")), QStringLiteral("📊 Poll: Wann?"));
        QCOMPARE(api->formatSnippet(QStringLiteral("image/png"), QStringLiteral("sticker")), QStringLiteral("Sticker"));
        QCOMPARE(api->formatSnippet(QStringLiteral("image/jpeg"), QStringLiteral("view_once")), QStringLiteral("📷 View-once photo"));

        // Our vote on Ben's poll.
        const QVariantMap poll = model.index(pollRow).data(MessageModel::PollRole).toMap();
        QVERIFY(!poll.value(QStringLiteral("options")).toList().first().toMap().value(QStringLiteral("mine")).toBool());
        api->votePoll(hike, model.index(pollRow).data(MessageModel::AuthorRole).toString(),
                      model.index(pollRow).data(MessageModel::TimestampRole).toLongLong(), {0});
        QTRY_VERIFY(model.index(pollRow).data(MessageModel::PollRole).toMap().value(QStringLiteral("options")).toList().first().toMap().value(QStringLiteral("mine")).toBool());
    }

    // Scheduled messages: listed per chat, changed, sent at their time; the chat list shows a failed last message.
    void scheduledMessagesAndLastStatus()
    {
        auto *api = SigmoModels::api();
        const QString lena = threadByTitle(QStringLiteral("Lena"));
        QCOMPARE(api->scheduledMessages(lena).size(), 1); // the sample one
        QSignalSpy changed(api, &SigmoApi::scheduledChanged);
        const qint64 at = QDateTime::currentMSecsSinceEpoch() + 3600'000;
        api->scheduleMessage(mia, at, QStringLiteral("Später"));
        QTRY_COMPARE(api->scheduledMessages(mia).size(), 1);
        QTRY_VERIFY(changed.contains(QVariantList{mia}));
        const qint64 id = api->scheduledMessages(mia).first().toMap().value(QStringLiteral("id")).toLongLong();
        api->updateScheduled(id, 0, QStringLiteral("Doch jetzt"));
        QTRY_COMPARE(api->scheduledMessages(mia).first().toMap().value(QStringLiteral("body")).toString(), QStringLiteral("Doch jetzt"));
        MessageModel model;
        model.setThread(mia);
        api->sendScheduledNow(id);
        QTRY_VERIFY(api->scheduledMessages(mia).isEmpty());
        QTRY_COMPARE(model.index(0).data(MessageModel::BodyRole).toString(), QStringLiteral("Doch jetzt"));

        // The demo message to Robert fails once connected.
        ThreadListModel threads;
        const QString robert = threadByTitle(QStringLiteral("Robert"));
        auto status = [&] {
            for (int i = 0; i < threads.rowCount(); ++i)
                if (threads.index(i).data(ThreadListModel::ThreadIdRole).toString() == robert)
                    return threads.index(i).data(ThreadListModel::LastStatusRole).toString();
            return QString();
        };
        QTRY_COMPARE(status(), QStringLiteral("failed"));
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

    void startErrorsWithoutCodes()
    {
        auto *api = SigmoModels::api();
        api->setCoreState(QStringLiteral("databaseFailed"), QStringLiteral("wrong_key: file is not a database"));
        QVERIFY(!api->coreError().isEmpty());
        QVERIFY(!api->coreError().contains(QStringLiteral("wrong_key")));
        QCOMPARE(api->coreErrorDetail(), QStringLiteral("file is not a database"));
        api->setCoreState(QStringLiteral("startFailed"), QStringLiteral("storage_full"));
        QVERIFY(!api->coreError().contains(QStringLiteral("storage_full")));
        QCOMPARE(api->coreErrorDetail(), QString());
        api->setCoreState(QStringLiteral("startFailed"), QStringLiteral("cannot create data directory"));
        QCOMPARE(api->coreErrorDetail(), QStringLiteral("cannot create data directory"));
        // Key errors come as sentences already.
        api->setCoreState(QStringLiteral("keyFailed"), QStringLiteral("The wallet did not answer."));
        QCOMPARE(api->coreError(), QStringLiteral("The wallet did not answer."));
        QCOMPARE(api->coreErrorDetail(), QString());
        api->setCoreState(QStringLiteral("running"));
        QVERIFY(api->coreError().isEmpty());
    }

    void contactAbout()
    {
        auto *api = SigmoModels::api();
        QString clara;
        for (const auto &c : core->query({{QStringLiteral("q"), QStringLiteral("contacts")}}).toArray())
            if (c.toObject().value(QStringLiteral("name")).toString() == QStringLiteral("Clara Wagner"))
                clara = c.toObject().value(QStringLiteral("aci")).toString();
        QVERIFY(!clara.isEmpty());
        QCOMPARE(api->contact(clara).value(QStringLiteral("about")).toString(), QStringLiteral("Fotografie und Berge"));
        QVERIFY(api->contact(clara).contains(QStringLiteral("about_emoji")));
    }

    void groupMember()
    {
        GroupMemberModel model;
        model.setGroup(hike);
        QVERIFY(model.memberCount() > 1);
        const QString aci = model.index(model.rowCount() - 1).data(GroupMemberModel::AciRole).toString();
        const QVariantMap m = model.member(aci);
        QCOMPARE(m.value(QStringLiteral("aci")).toString(), aci);
        QCOMPARE(m.value(QStringLiteral("name")), model.index(model.rowCount() - 1).data(GroupMemberModel::NameRole));
        QVERIFY(m.contains(QStringLiteral("isAdmin")));
        QVERIFY(m.contains(QStringLiteral("pending")));
        QVERIFY(model.member(QStringLiteral("00000000-0000-4000-8000-000000000000")).isEmpty());
    }

    void snippetsAndLastAuthor()
    {
        auto *api = SigmoModels::api();
        QCOMPARE(api->formatSnippet(QStringLiteral("image/jpeg")), QStringLiteral("📷 Photo"));
        QCOMPARE(api->formatSnippet(QStringLiteral("audio/aac")), QStringLiteral("🎤 Voice message"));
        QCOMPARE(api->formatSnippet(QStringLiteral("application/pdf")), QStringLiteral("📎 File"));
        QCOMPARE(api->formatSnippet(QStringLiteral("and/or maybe")), QStringLiteral("and/or maybe"));
        QCOMPARE(api->formatSnippet(QStringLiteral("and/or")), QStringLiteral("and/or"));
        QCOMPARE(api->formatSnippet(QStringLiteral("Mietvertrag.pdf")), QStringLiteral("Mietvertrag.pdf"));
        QVERIFY(ContactDirectory::looksLikeUuid(api->aci()));
        QVERIFY(!ContactDirectory::looksLikeUuid(QStringLiteral("Mia Hoffmann")));

        // Own last message: empty last_author from the core, "You" in the model.
        ThreadListModel model;
        const QString jonas = threadByTitle(QStringLiteral("Jonas"));
        const int row = model.indexOf(jonas);
        QVERIFY(row >= 0);
        QVERIFY(model.index(row).data(ThreadListModel::LastFromSelfRole).toBool());
        QCOMPARE(model.index(row).data(ThreadListModel::LastAuthorRole).toString(), QStringLiteral("You"));
        // unread_total from the core (muted threads excluded) matches the API.
        QCOMPARE(core->query({{QStringLiteral("q"), QStringLiteral("unread_total")}}).toInt(), api->unreadTotal());
        QVERIFY(core->query({{QStringLiteral("q"), QStringLiteral("thread")}, {QStringLiteral("thread"), QStringLiteral("c:none")}}).isNull());
    }

    void searchAndExpiry()
    {
        auto *api = SigmoModels::api();
        MessageModel model;
        model.setProperty("pageSize", 10);
        model.setThread(hike);
        // Search in the core: newest first, case-insensitive.
        const auto hits = model.search(QStringLiteral("TREFFPUNKT"));
        QVERIFY(hits.size() >= 2);
        QVERIFY(hits.first().toMap().value(QStringLiteral("ts")).toLongLong() > hits.last().toMap().value(QStringLiteral("ts")).toLongLong());
        QVERIFY(model.search(QStringLiteral("gibt es nicht")).isEmpty());

        // Timer from the thread (expire_timer, as the core sends it), then set through the command.
        const QString lena = threadByTitle(QStringLiteral("Lena"));
        QVERIFY(api->thread(lena).contains(QStringLiteral("expire_timer")));
        QCOMPARE(api->thread(lena).value(QStringLiteral("expire_timer")).toInt(), 604800);
        QCOMPARE(api->thread(mia).value(QStringLiteral("expire_timer")).toInt(), 0);
        QSignalSpy finished(api, &SigmoApi::commandFinished);
        const qint64 id = api->setExpiry(mia, 3600);
        QTRY_VERIFY(std::any_of(finished.cbegin(), finished.cend(), [id](const auto &args) { return args.at(0).toLongLong() == id && args.at(1).toBool(); }));
        QCOMPARE(api->thread(mia).value(QStringLiteral("expire_timer")).toInt(), 3600);
        QCOMPARE(api->formatExpiry(3600), QStringLiteral("1 hour"));
        // Voice notes on the device carry their length, as from the core.
        bool sawVoice = false;
        for (const auto &v : api->core()->query({{QStringLiteral("q"), QStringLiteral("messages")}, {QStringLiteral("thread"), mia}, {QStringLiteral("limit"), 500}}).toArray()) {
            for (const auto &a : v.toObject().value(QStringLiteral("attachments")).toArray()) {
                const auto o = a.toObject();
                if (o.value(QStringLiteral("voice_note")).toBool() && o.value(QStringLiteral("state")).toString() == QLatin1String("ready")) {
                    QVERIFY(o.value(QStringLiteral("duration_ms")).toInt() > 0);
                    sawVoice = true;
                }
            }
        }
        QVERIFY(sawVoice);
        QCOMPARE(api->formatExpiry(0), QStringLiteral("Off"));
        api->setExpiry(mia, 0);
    }

    void phoneBook()
    {
        auto *api = SigmoModels::api();
        AddressBook &book = *session->addressBook();

        // Nothing changes before the user turns it on.
        ContactModel contacts;
        contacts.setProperty("includePhoneBook", true);
        QCOMPARE(contacts.phoneBookCount(), 0);
        const QString kaiThread = threadByTitle(QStringLiteral("+4915100000114"));
        QVERIFY(!kaiThread.isEmpty());
        QCOMPARE(api->thread(kaiThread).value(QStringLiteral("title")).toString(), QStringLiteral("+49 151 00000114"));

        QSignalSpy changed(api, &SigmoApi::phoneBookChanged);
        session->settings()->setAddressBookEnabled(true);
        QTRY_VERIFY(book.size() > 5);
        QVERIFY(api->phoneBookActive());

        // Phone book name wins over profile name and number; profile picture wins over the phone book photo.
        QCOMPARE(api->thread(kaiThread).value(QStringLiteral("title")).toString(), QStringLiteral("Kai Richter"));
        ThreadListModel threads;
        const QString famThread = threadByTitle(QStringLiteral("Familie"));
        QVERIFY(!famThread.isEmpty());
        MessageModel messages;
        messages.setThread(famThread);
        bool sawMama = false;
        for (int i = 0; i < messages.rowCount(); ++i)
            sawMama = sawMama || messages.index(i).data(MessageModel::AuthorNameRole).toString() == QStringLiteral("Mama");
        QVERIFY(sawMama);

        QString ben, sabine;
        for (const auto &c : core->query({{QStringLiteral("q"), QStringLiteral("contacts")}}).toArray()) {
            const auto o = c.toObject();
            if (o.value(QStringLiteral("number")).toString() == QStringLiteral("+4915100000104"))
                ben = o.value(QStringLiteral("aci")).toString();
            if (o.value(QStringLiteral("number")).toString() == QStringLiteral("+4915100000109"))
                sabine = o.value(QStringLiteral("aci")).toString();
        }
        QVERIFY(api->contactAvatar(ben).startsWith(QStringLiteral("image://sigmo-phonebook/+4915100000104/")));
        QVERIFY(!api->contactAvatar(sabine).startsWith(QStringLiteral("image:")));
        QVERIFY(!api->contactAvatar(sabine).isEmpty());
        QVERIFY(!api->contacts()->phoneBookImage(QStringLiteral("+4915100000104")).isNull());

        // Phone book rows: only numbers that are not Signal contacts (nor the own number), filter by name or digits.
        contacts.reload();
        QVERIFY(contacts.phoneBookCount() >= 6);
        for (int i = contacts.contactCount(); i < contacts.rowCount(); ++i) {
            const auto idx = contacts.index(i);
            QCOMPARE(idx.data(ContactModel::KindRole).toString(), QStringLiteral("phonebook"));
            QVERIFY(idx.data(ContactModel::SectionRole).toString().startsWith(QStringLiteral("pb:")));
            QVERIFY(idx.data(ContactModel::NumberRole).toString() != QStringLiteral("+4915100000109"));
        }
        QCOMPARE(contacts.firstPhoneBookSection(), contacts.index(contacts.contactCount()).data(ContactModel::SectionRole).toString());
        contacts.setFilterText(QStringLiteral("Mama"));
        QCOMPARE(contacts.contactCount(), 1); // Sabine, found by her phone book name
        QCOMPARE(contacts.phoneBookCount(), 0);
        contacts.setFilterText(QStringLiteral("0176 222"));
        QCOMPARE(contacts.phoneBookCount(), 1);

        PhoneBookModel pb;
        pb.componentComplete();
        QVERIFY(pb.active());
        QVERIFY(pb.count() >= 6);
        pb.setFilterText(QStringLiteral("greta"));
        QCOMPARE(pb.count(), 1);
        QCOMPARE(pb.index(0).data(PhoneBookModel::NumberRole).toString(), QStringLiteral("+46701234567"));
        pb.setExcludeSignalContacts(false);
        pb.setFilterText(QStringLiteral("Mama"));
        QCOMPARE(pb.count(), 1);

        // Unknown contact (no name, no number): "Unknown" instead of the ACI.
        const QString solar = threadByTitle(QStringLiteral("Balkon"));
        messages.setThread(solar);
        bool sawUnknown = false;
        for (int i = 0; i < messages.rowCount(); ++i) {
            const QString name = messages.index(i).data(MessageModel::AuthorNameRole).toString();
            QVERIFY(!ContactDirectory::looksLikeUuid(name));
            sawUnknown = sawUnknown || name == QStringLiteral("Unknown");
        }
        QVERIFY(sawUnknown);

        session->settings()->setAddressBookEnabled(false);
        QVERIFY(!api->phoneBookActive());
        QCOMPARE(api->thread(kaiThread).value(QStringLiteral("title")).toString(), QStringLiteral("+49 151 00000114"));
    }

    // The list of "New chat" asks for the picture of a phone book row when it is shown, not for all of them.
    void phoneBookPicturesOnDemand()
    {
        AddressBook &book = *session->addressBook();
        PicturesModel people;
        book.setSourceModel(&people);
        session->settings()->setAddressBookEnabled(true);
        ContactModel contacts;
        contacts.setProperty("includePhoneBook", true);
        QTRY_COMPARE(contacts.phoneBookCount(), 200);
        contacts.setFilterText(QStringLiteral("Person"));
        QCOMPARE(contacts.phoneBookCount(), 200);
        QCOMPARE(people.pictures, 0);
        const auto row = contacts.index(contacts.contactCount() + 7);
        QVERIFY(row.data(ContactModel::AvatarRole).toString().startsWith(QStringLiteral("image://sigmo-phonebook/+49305000007/")));
        QCOMPARE(people.pictures, 1);
        session->settings()->setAddressBookEnabled(false);
        book.setSourceModel(DemoPhoneBook::create(session));
    }

    // Last: the phone unlinks this device. As in Signal Desktop its chats, messages and names stay readable.
    void unlinkedKeepsChatsReadable()
    {
        auto *api = SigmoModels::api();
        ThreadListModel threads;
        const int count = threads.rowCount();
        QVERIFY(count > 3);
        session->unlink();
        QTRY_COMPARE(api->accountState(), QStringLiteral("unlinked"));
        QVERIFY(!api->registered());
        QVERIFY(api->hasAccount());
        QCOMPARE(threads.rowCount(), count);
        MessageModel messages;
        messages.setThread(mia);
        QVERIFY(messages.rowCount() > 0);
        QCOMPARE(api->thread(mia).value(QStringLiteral("title")).toString().section(QLatin1Char(' '), 0, 0), QStringLiteral("Mia"));
        QVERIFY(!api->contacts()->contacts().isEmpty());
    }
};

QTEST_MAIN(TestModels)
#include "tst_models.moc"

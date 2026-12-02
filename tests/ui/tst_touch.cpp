// SPDX-License-Identifier: AGPL-3.0-or-later
// Touch input on the real QML in the demo mode: a tap opens a chat without any menu, a long press or a right
// click opens the menu; a tap on a person in a group shows that person.
#include "SigmoApi.h"
#include "SigmoModels.h"
#include "demo/DemoSession.h"

#include <functional>

#include <KLocalizedQmlContext>
#include <KLocalizedString>

#include <QJsonArray>
#include <QPointer>
#include <QPointingDevice>
#include <QQmlApplicationEngine>
#include <QQmlExtensionPlugin>
#include <QQmlListReference>
#include <QQuickItem>
#include <QQuickStyle>
#include <QQuickWindow>
#include <QSignalSpy>
#include <QStandardPaths>
#include <QStyleHints>
#include <QDateTime>
#include <QTest>

Q_IMPORT_QML_PLUGIN(org_sigmo_uiPlugin)

class TestTouch : public QObject
{
    Q_OBJECT

    DemoSession *session = nullptr;
    QQmlApplicationEngine *engine = nullptr;
    QQuickWindow *window = nullptr;
    QPointingDevice *touch = nullptr;

    QObject *find(const char *name) const
    {
        return window->findChild<QObject *>(QString::fromLatin1(name));
    }

    // Visible delegate of a ListView found by object name (below the open chat page when there is one: closed ones
    // may still exist until they are deleted).
    QQuickItem *rowOf(const char *listName, int row) const
    {
        auto *chat = window->property("chatPage").value<QObject *>();
        QObject *list = chat ? chat->findChild<QObject *>(QString::fromLatin1(listName)) : nullptr;
        if (!list)
            list = find(listName);
        if (!list)
            return nullptr;
        QQuickItem *item = nullptr;
        QMetaObject::invokeMethod(list, "itemAtIndex", Q_RETURN_ARG(QQuickItem *, item), Q_ARG(int, row));
        return item;
    }

    QPoint centerOf(QQuickItem *item) const
    {
        return item->mapToScene(QPointF(item->width() / 2, item->height() / 2)).toPoint();
    }

    void tap(QQuickItem *item)
    {
        const QPoint pt = centerOf(item);
        QTest::touchEvent(window, touch).press(0, pt, window);
        QTest::qWait(80);
        QTest::touchEvent(window, touch).release(0, pt, window);
        QTest::qWait(300);
    }

    void longPress(QQuickItem *item)
    {
        const QPoint pt = centerOf(item);
        QTest::touchEvent(window, touch).press(0, pt, window);
        QTest::qWait(1500);
        QTest::touchEvent(window, touch).release(0, pt, window);
        QTest::qWait(300);
    }

    // Page on top of the window's layers (full-window pages such as the person view), or null.
    QQuickItem *topLayer() const
    {
        auto *pageStack = window->property("pageStack").value<QObject *>();
        auto *layers = pageStack ? pageStack->property("layers").value<QObject *>() : nullptr;
        return layers && layers->property("depth").toInt() > 1 ? layers->property("currentItem").value<QQuickItem *>() : nullptr;
    }

    // Visible items with an object name, through the item tree (Repeater rows are not QObject children).
    static void itemsNamed(QQuickItem *item, const QString &name, QList<QQuickItem *> &out)
    {
        if (!item || !item->isVisible())
            return;
        if (item->objectName() == name)
            out << item;
        for (QQuickItem *child : item->childItems())
            itemsNamed(child, name, out);
    }

    bool opened(const char *popup) const
    {
        QObject *o = find(popup);
        return o && o->property("opened").toBool();
    }

    void closePopup(const char *popup)
    {
        if (QObject *o = find(popup))
            QMetaObject::invokeMethod(o, "close");
        QTest::qWait(300);
    }

    // The visible header button of a page action, found through the action it shows.
    // (Kirigami's toolbar builds them outside the QObject tree: walk the items.)
    static QQuickItem *buttonOf(QQuickItem *item, QObject *action)
    {
        if (!item || !item->isVisible())
            return nullptr;
        if (item->width() > 0 && item->property("action").value<QObject *>() == action)
            return item;
        for (QQuickItem *child : item->childItems()) {
            if (QQuickItem *found = buttonOf(child, action))
                return found;
        }
        return nullptr;
    }
    QQuickItem *buttonOf(QObject *action) const
    {
        return buttonOf(window->contentItem(), action);
    }

    // The phone's on-screen keyboard: the window is shorter while a text field has the focus and grows back as soon
    // as the focus leaves it (the compositor resizes the window), so the layout jumps under a resting finger.
    QMetaObject::Connection keyboard;
    void simulateKeyboard(bool on)
    {
        QObject::disconnect(keyboard);
        const auto follow = [this] {
            QQuickItem *focus = window->activeFocusItem();
            const bool open = focus && (focus->flags() & QQuickItem::ItemAcceptsInputMethod);
            window->resize(415, open ? 520 : 920);
        };
        if (on)
            keyboard = connect(window, &QQuickWindow::activeFocusItemChanged, this, follow);
        else
            window->resize(415, 920);
    }

private Q_SLOTS:
    void initTestCase()
    {
        if (qEnvironmentVariableIsEmpty("QT_QUICK_CONTROLS_STYLE"))
            QQuickStyle::setStyle(QStringLiteral("org.kde.breeze"));
        QCoreApplication::setOrganizationName(QStringLiteral("sigmo-test"));
        QCoreApplication::setApplicationName(QStringLiteral("tst_touch"));
        QStandardPaths::setTestModeEnabled(true);
        KLocalizedString::setApplicationDomain("sigmo");
        // As on the phone (KDE platform theme); the offscreen platform has hover effects off, so a tap would never
        // leave a control hovered.
        QGuiApplication::styleHints()->setUseHoverEffects(true);
        DemoSession::Options options;
        // Linking an unlinked device again (last test) completes quickly.
        options.linkDelayMs = 300;
        session = new DemoSession(options, this);
        session->setUpModels();
        touch = QTest::createTouchDevice();
        engine = new QQmlApplicationEngine(this);
        KLocalization::setupLocalizedContext(engine);
        engine->loadFromModule("org.sigmo.ui", "Main");
        QVERIFY(!engine->rootObjects().isEmpty());
        window = qobject_cast<QQuickWindow *>(engine->rootObjects().constFirst());
        QVERIFY(window);
        window->resize(415, 920);
        window->show();
        QVERIFY(QTest::qWaitForWindowExposed(window));
        QTest::qWait(300);
    }

    void tapOpensChatWithoutMenu()
    {
        QQuickItem *row = rowOf("threadList", 0);
        QVERIFY(row);
        tap(row);
        QVERIFY(!SigmoModels::api()->activeThread().isEmpty());
        QVERIFY2(!opened("threadSheet"), "a tap must not open the chat menu");
    }

    // One column: the back button closes the chat (no longer active, page hidden with its back button's tooltip). The
    // page is kept for the next chat, which opens in it.
    void backClosesChat()
    {
        QTest::qWait(500);
        QVERIFY(window->property("chatPage").value<QObject *>());
        // Kirigami's back button in the chat header (an inline component "NavButton").
        QQuickItem *back = nullptr;
        for (auto *b : window->findChildren<QQuickItem *>()) {
            if (b->isVisible() && QByteArray(b->metaObject()->className()).startsWith("NavButton")
                && b->mapToScene(QPointF(0, 0)).x() < window->width() / 2)
                back = b;
        }
        QVERIFY(back);
        QPointer<QObject> chat = window->property("chatPage").value<QObject *>();
        tap(back);
        QVERIFY(SigmoModels::api()->activeThread().isEmpty());
        QTRY_VERIFY(!window->property("chatPage").value<QObject *>());
        QVERIFY(chat);
        QVERIFY(!chat->property("visible").toBool());
        for (auto *tip : window->findChildren<QObject *>()) {
            if (tip->inherits("QQuickToolTip"))
                QVERIFY2(!tip->property("visible").toBool(), qPrintable(tip->property("text").toString()));
        }
        // Open again for the next test, in the same page.
        tap(rowOf("threadList", 0));
        QVERIFY(!SigmoModels::api()->activeThread().isEmpty());
        QCOMPARE(window->property("chatPage").value<QObject *>(), chat.data());
        QVERIFY(chat->property("visible").toBool());
    }

    void tapOnMessageOpensNoMenu()
    {
        QTRY_VERIFY(rowOf("messageList", 0));
        // Newest plain text message (system and call lines have no menu at all).
        QQuickItem *bubble = nullptr;
        for (int i = 0; i < 10 && !bubble; ++i) {
            QQuickItem *row = rowOf("messageList", i);
            if (row && row->property("kind").toString() == QLatin1String("text") && row->property("attachments").toList().isEmpty()
                && !row->property("body").toString().contains(QLatin1String("://")))
                bubble = row;
        }
        QVERIFY(bubble);
        tap(bubble);
        QVERIFY2(!opened("messageMenu"), "a tap must not open the message menu");
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    void tapOnAuthorShowsPerson()
    {
        const QString group = session->threadByTitle(QStringLiteral("Wander"));
        QVERIFY(!group.isEmpty());
        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, group));
        // Until the page has slid in.
        QTest::qWait(800);
        QTRY_VERIFY(rowOf("messageList", 0));
        // A message from someone else with the author's picture next to it.
        QQuickItem *avatar = nullptr;
        QString author;
        for (int i = 0; i < 30 && !avatar; ++i) {
            QQuickItem *row = rowOf("messageList", i);
            auto *a = row ? row->findChild<QQuickItem *>(QStringLiteral("authorAvatar")) : nullptr;
            if (a && a->isVisible() && row->property("showAvatar").toBool()) {
                avatar = a;
                author = row->property("author").toString();
            }
        }
        QVERIFY(avatar);
        tap(avatar);
        QQuickItem *person = topLayer();
        QVERIFY(person);
        QCOMPARE(person->property("threadId").toString(), QStringLiteral("c:") + author);
        QCOMPARE(person->property("groupId").toString(), group);
        QVERIFY2(!opened("messageMenu"), "a tap on the author must not open the message menu");
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    void tapOnMemberShowsPerson()
    {
        const QString group = session->threadByTitle(QStringLiteral("Wander"));
        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, group));
        const QVariantMap props{{QStringLiteral("threadId"), group}};
        QMetaObject::invokeMethod(window, "openLayer", Q_ARG(QVariant, QStringLiteral("pages/GroupMembersPage.qml")),
                                  Q_ARG(QVariant, props));
        QTest::qWait(500);
        // Row 0 is the user, who cannot be tapped; row 1 is another member.
        QQuickItem *row = rowOf("memberList", 1);
        QVERIFY(row);
        const QString aci = row->property("aci").toString();
        tap(row);
        QQuickItem *person = topLayer();
        QVERIFY(person);
        QCOMPARE(person->property("threadId").toString(), QStringLiteral("c:") + aci);
        QCOMPARE(person->property("groupId").toString(), group);
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    // New chat: the search field has the focus once the page is open, typing lands there.
    void newChatTypesIntoSearch()
    {
        QMetaObject::invokeMethod(window, "openLayer", Q_ARG(QVariant, QStringLiteral("pages/NewChatPage.qml")), Q_ARG(QVariant, QVariantMap()));
        QTest::qWait(800);
        auto *field = qobject_cast<QQuickItem *>(find("newChatSearch"));
        QVERIFY(field);
        QTRY_VERIFY(field->hasActiveFocus());
        for (const char c : {'L', 'e', 'n', 'a'})
            QTest::keyClick(window, c);
        QCOMPARE(field->property("text").toString(), QStringLiteral("Lena"));
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    // A page opened as layer shows its actions in the header on mobile too ("Next" of the new group).
    void layerShowsPageActions()
    {
        QMetaObject::invokeMethod(window, "openLayer", Q_ARG(QVariant, QStringLiteral("pages/NewGroupPage.qml")),
                                  Q_ARG(QVariant, QVariantMap()));
        QTest::qWait(500);
        QQuickItem *page = topLayer();
        QVERIFY(page);
        auto *header = page->property("globalToolBarItem").value<QQuickItem *>();
        QVERIFY(header);
        QQuickItem *toolBar = nullptr;
        for (QQuickItem *item : header->findChildren<QQuickItem *>()) {
            if (QByteArray(item->metaObject()->className()).contains("ActionToolBar"))
                toolBar = item;
        }
        QVERIFY(toolBar);
        QVERIFY2(QQmlListReference(toolBar, "actions").count() > 0, "the header of a layer must carry the page actions");
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    // Search in the chat list: a message hit opens its chat at that message.
    void messageHitOpensChatAtMessage()
    {
        auto *list = window->property("chatListPage").value<QObject *>();
        QVERIFY(list);
        QMetaObject::invokeMethod(list, "previewSearch", Q_ARG(QVariant, QStringLiteral("Treffpunkt")));
        QList<QQuickItem *> hits;
        QTRY_VERIFY((hits.clear(), itemsNamed(window->contentItem(), QStringLiteral("messageHit"), hits), hits.size() >= 2));
        // The oldest hit: the chat has to scroll back to it.
        QQuickItem *hit = nullptr;
        for (auto *h : std::as_const(hits)) {
            if (!hit || h->property("ts").toLongLong() < hit->property("ts").toLongLong())
                hit = h;
        }
        QVERIFY(hit && hit->isVisible());
        const QVariant id = hit->property("messageId");
        tap(hit);
        QCOMPARE(SigmoModels::api()->activeThread(), session->threadByTitle(QStringLiteral("Wander")));
        QTest::qWait(1500);
        auto *chat = window->property("chatPage").value<QObject *>();
        auto *messages = chat ? chat->findChild<QQuickItem *>(QStringLiteral("messageList")) : nullptr;
        QVERIFY(messages);
        QQuickItem *row = nullptr;
        for (int i = 0; i < 200 && !row; ++i) {
            QQuickItem *item = rowOf("messageList", i);
            if (item && item->property("messageId") == id)
                row = item;
        }
        QVERIFY(row);
        const QPointF top = row->mapToItem(messages, QPointF(0, 0));
        QVERIFY2(top.y() + row->height() > 0 && top.y() < messages->height(), "the hit is on screen");
        QMetaObject::invokeMethod(list, "previewSearch", Q_ARG(QVariant, QString()));
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    void longPressOpensMenu()
    {
        QQuickItem *row = rowOf("threadList", 0);
        QVERIFY(row);
        longPress(row);
        QVERIFY(opened("threadSheet"));
        QVERIFY(SigmoModels::api()->activeThread().isEmpty());
        closePopup("threadSheet");
    }

    void rightClickOpensMenu()
    {
        QQuickItem *row = rowOf("threadList", 0);
        QVERIFY(row);
        QTest::mouseClick(window, Qt::RightButton, {}, centerOf(row));
        QTest::qWait(300);
        QVERIFY(opened("threadSheet"));
        QVERIFY(SigmoModels::api()->activeThread().isEmpty());
        closePopup("threadSheet");
    }

    // Search in the chat list: back empties and closes it.
    void backClosesListSearch()
    {
        auto *button = qobject_cast<QQuickItem *>(find("listSearchButton"));
        QVERIFY(button);
        tap(button);
        auto *field = qobject_cast<QQuickItem *>(find("listSearchField"));
        QVERIFY(field && field->isVisible());
        QTRY_VERIFY(field->hasActiveFocus());
        for (const char c : {'M', 'i'})
            QTest::keyClick(window, c);
        QCOMPARE(field->property("text").toString(), QStringLiteral("Mi"));
        auto *back = qobject_cast<QQuickItem *>(find("listBackButton"));
        QVERIFY(back && back->isVisible());
        tap(back);
        QVERIFY(!field->isVisible());
        QVERIFY(!back->isVisible());
        QCOMPARE(field->property("text").toString(), QString());
        // Opened again, the search starts empty; the back key closes it too.
        tap(button);
        QTRY_VERIFY(field->hasActiveFocus());
        QCOMPARE(field->property("text").toString(), QString());
        QTest::keyClick(window, Qt::Key_Back);
        QVERIFY(!field->isVisible());
    }

    // Sending with one tap: the send button does not take the focus from the text field (on the phone that closed
    // the keyboard on press, the layout jumped and the release missed the button). The keyboard stays open.
    void sendKeepsFocusInField()
    {
        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, session->threadByTitle(QStringLiteral("Mia"))));
        QTest::qWait(800);
        auto *chat = window->property("chatPage").value<QObject *>();
        QVERIFY(chat);
        auto *field = chat->findChild<QQuickItem *>(QStringLiteral("composerField"));
        auto *send = chat->findChild<QQuickItem *>(QStringLiteral("sendButton"));
        QVERIFY(field && send);
        tap(field);
        QTRY_VERIFY(field->hasActiveFocus());
        for (const char c : {'H', 'i'})
            QTest::keyClick(window, c);
        QCOMPARE(field->property("text").toString(), QStringLiteral("Hi"));
        tap(send);
        QCOMPARE(field->property("text").toString(), QString());
        QVERIFY2(field->hasActiveFocus(), "the text field keeps the focus after sending");
    }

    // Whatever the user publishes (text, poll, a scheduled message sent now, a reply), the list goes to it, also
    // when it was scrolled up or opened at an old message.
    void ownMessageScrollsToNewest()
    {
        auto *api = SigmoModels::api();
        const QString hike = session->threadByTitle(QStringLiteral("Wandergruppe"));
        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, hike));
        QTest::qWait(800);
        auto *chat = window->property("chatPage").value<QObject *>();
        QVERIFY(chat);
        auto *list = chat->findChild<QQuickItem *>(QStringLiteral("messageList"));
        QVERIFY(list);
        auto scrollUp = [&] {
            QTest::qWait(1200); // the opened chat settles at the newest message first
            QMetaObject::invokeMethod(list, "positionViewAtEnd");
            QTest::qWait(300);
            QTRY_VERIFY(!list->property("atNewest").toBool());
        };
        auto newestBody = [&] {
            QQuickItem *row = rowOf("messageList", 0);
            return row ? row->property("body").toString() : QString();
        };
        const std::function<void()> publish[] = {
            [&] { api->sendMessage(hike, QStringLiteral("Text nach oben")); },
            [&] { api->createPoll(hike, QStringLiteral("Umfrage nach oben?"), {QStringLiteral("ja"), QStringLiteral("nein")}, false); },
            [&] {
                api->scheduleMessage(hike, QDateTime::currentMSecsSinceEpoch() + 3600'000, QStringLiteral("Geplant, jetzt"));
                QTRY_VERIFY(!api->scheduledMessages(hike).isEmpty());
                api->sendScheduledNow(api->scheduledMessages(hike).last().toMap().value(QStringLiteral("id")).toLongLong());
            },
        };
        const QStringList bodies{QStringLiteral("Text nach oben"), QStringLiteral("Umfrage nach oben?"), QStringLiteral("Geplant, jetzt")};
        for (int i = 0; i < 3; ++i) {
            scrollUp();
            publish[i]();
            QTRY_COMPARE(newestBody(), bodies[i]);
            QTRY_VERIFY2(list->property("atNewest").toBool(), qPrintable(bodies[i]));
            // and stays there while the new row settles
            QTest::qWait(1200);
            QVERIFY2(list->property("atNewest").toBool(), qPrintable(bodies[i]));
        }
        // A poll through its dialog (closing it gives the focus back to the input field).
        scrollUp();
        QMetaObject::invokeMethod(chat, "previewComposer", Q_ARG(QVariant, QStringLiteral("poll")));
        QObject *pollPopup = chat->findChild<QObject *>(QStringLiteral("pollDialog"));
        QVERIFY(pollPopup);
        QTRY_VERIFY(pollPopup->property("opened").toBool());
        QObject *pollDialog = pollPopup->property("item").value<QObject *>();
        QMetaObject::invokeMethod(pollDialog, "create", Q_ARG(QString, QStringLiteral("Mit Dialog?")),
                                  Q_ARG(QVariant, QVariant(QStringList{QStringLiteral("a"), QStringLiteral("b")})), Q_ARG(bool, false));
        QMetaObject::invokeMethod(pollDialog, "close");
        QTRY_COMPARE(newestBody(), QStringLiteral("Mit Dialog?"));
        QTRY_VERIFY(list->property("atNewest").toBool());
        QTest::qWait(1200);
        QVERIFY(list->property("atNewest").toBool());
        // Then the keyboard opens (the input field has the focus again): the view gets smaller.
        window->resize(415, 560);
        QTest::qWait(600);
        QVERIFY2(list->property("atNewest").toBool(), "the new message stays on screen above the keyboard");
        window->resize(415, 920);
        QTest::qWait(300);

        // Typed and sent with the send button.
        scrollUp();
        auto *field = chat->findChild<QQuickItem *>(QStringLiteral("composerField"));
        QVERIFY(field);
        tap(field);
        for (const char c : {'O', 'k'})
            QTest::keyClick(window, c);
        tap(chat->findChild<QQuickItem *>(QStringLiteral("sendButton")));
        QTRY_COMPARE(newestBody(), QStringLiteral("Ok"));
        QTRY_VERIFY(list->property("atNewest").toBool());
        QTest::qWait(1200);
        QVERIFY(list->property("atNewest").toBool());
    }

    // Holding send asks when to send; the message is then scheduled instead of sent.
    void longPressOnSendSchedules()
    {
        const QString mia = session->threadByTitle(QStringLiteral("Mia"));
        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, mia));
        QTest::qWait(800);
        auto *chat = window->property("chatPage").value<QObject *>();
        QVERIFY(chat);
        auto *field = chat->findChild<QQuickItem *>(QStringLiteral("composerField"));
        auto *send = chat->findChild<QQuickItem *>(QStringLiteral("sendButton"));
        auto *dialog = chat->findChild<QObject *>(QStringLiteral("scheduleDialog"));
        QVERIFY(field && send && dialog);
        tap(field);
        for (const char c : {'L', 'a', 't', 'e', 'r'})
            QTest::keyClick(window, c);
        longPress(send);
        QTRY_VERIFY(dialog->property("opened").toBool());
        QCOMPARE(field->property("text").toString(), QStringLiteral("Later"));
        const int before = SigmoModels::api()->scheduledMessages(mia).size();
        // The dialog is built on first use (a LazyPopup): its signal is on the loaded item.
        QMetaObject::invokeMethod(dialog->property("item").value<QObject *>(), "chosen",
                                  Q_ARG(double, double(QDateTime::currentMSecsSinceEpoch() + 3600'000)));
        QCOMPARE(field->property("text").toString(), QString());
        QTRY_COMPARE(SigmoModels::api()->scheduledMessages(mia).size(), before + 1);
        QMetaObject::invokeMethod(dialog, "close");
        QTest::qWait(300);
    }

    // A tap leaves no tooltip behind (touch kept the button "hovered", its tooltip covered the menu) and no focus
    // frame on the button once the menu is closed.
    void tapShowsNoTooltip()
    {
        auto *chat = window->property("chatPage").value<QObject *>();
        QVERIFY(chat);
        auto *attach = chat->findChild<QQuickItem *>(QStringLiteral("attachButton"));
        QVERIFY(attach);
        auto *menu = chat->findChild<QObject *>(QStringLiteral("attachMenu"));
        QVERIFY(menu);
        tap(attach);
        QVERIFY(menu->property("opened").toBool());
        QVERIFY(!attach->property("hovered").toBool());
        QTest::qWait(1500);
        for (auto *tip : window->findChildren<QObject *>()) {
            if (tip->inherits("QQuickToolTip"))
                QVERIFY2(!tip->property("visible").toBool(), qPrintable(tip->property("text").toString()));
        }
        QMetaObject::invokeMethod(menu, "close");
        QTest::qWait(300);
        QVERIFY(!attach->property("visualFocus").toBool());
        QVERIFY(!attach->hasActiveFocus());
        // A mouse still hovers (tooltips on the desktop).
        QTest::mouseMove(window, centerOf(attach));
        QTRY_VERIFY(attach->property("hovered").toBool());
        QTest::mouseMove(window, QPoint(window->width() / 2, 10));
    }

    // New group: the picked people (chips under the search field) do not cover the start of the list, also with the
    // keyboard open (window shorter) while picking from search results.
    void groupChipsKeepListVisible()
    {
        QMetaObject::invokeMethod(window, "openLayer", Q_ARG(QVariant, QStringLiteral("pages/NewGroupPage.qml")),
                                  Q_ARG(QVariant, QVariantMap()));
        QTest::qWait(800);
        QQuickItem *page = topLayer();
        QVERIFY(page);
        auto *header = page->findChild<QQuickItem *>(QStringLiteral("groupHeader"));
        auto *list = page->findChild<QQuickItem *>(QStringLiteral("groupContactList"));
        auto *search = page->findChild<QQuickItem *>(QStringLiteral("groupSearchField"));
        QVERIFY(header && list && search);
        const auto row = [list](int i) {
            QQuickItem *item = nullptr;
            QMetaObject::invokeMethod(list, "itemAtIndex", Q_RETURN_ARG(QQuickItem *, item), Q_ARG(int, i));
            return item;
        };
        const auto headerBottom = [header] { return header->mapToScene(QPointF(0, header->height())).y(); };
        tap(search);
        window->resize(415, 520);
        QTest::qWait(300);
        for (const char c : {'M', 'i'})
            QTest::keyClick(window, c);
        QTest::qWait(300);
        QVERIFY(row(0));
        tap(row(0));
        search->setProperty("text", QString());
        window->resize(415, 920);
        QTest::qWait(500);
        QVERIFY(row(0));
        QVERIFY2(row(0)->mapToScene(QPointF(0, 0)).y() >= headerBottom(), "the first contact is below the chips");
        // The check box of a row shows whether the person is picked; a tap on it picks like a tap on the row.
        const auto box = [](QQuickItem *r) { return r->findChild<QQuickItem *>(QStringLiteral("selectionBox")); };
        const auto boxShown = [](QQuickItem *b) {
            auto *indicator = b->property("indicator").value<QQuickItem *>();
            return b->isVisible() && b->width() > 0 && indicator && indicator->isVisible() && indicator->width() > 0;
        };
        QVERIFY(box(row(0)) && box(row(1)));
        QVERIFY2(boxShown(box(row(1))), "the check box of an unpicked person is drawn");
        QVERIFY(!box(row(1))->property("checked").toBool());
        tap(box(row(1)));
        QVERIFY(box(row(1))->property("checked").toBool());
        QVERIFY(boxShown(box(row(1))));
        tap(row(1));
        QVERIFY(!box(row(1))->property("checked").toBool());
        // More people: the chip row keeps its height.
        const qreal height = header->height();
        tap(row(2));
        tap(row(3));
        QCOMPARE(header->height(), height);
        QVERIFY(row(0)->mapToScene(QPointF(0, 0)).y() >= headerBottom());
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    // Long press on send opens "send later"; lifting the finger (outside the dialog) does not close it again, the
    // suggestions and the time buttons are finger-sized.
    void longPressSendSchedules()
    {
        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, session->threadByTitle(QStringLiteral("Mia"))));
        QTest::qWait(800);
        auto *chat = window->property("chatPage").value<QObject *>();
        QVERIFY(chat);
        auto *field = chat->findChild<QQuickItem *>(QStringLiteral("composerField"));
        auto *send = chat->findChild<QQuickItem *>(QStringLiteral("sendButton"));
        auto *dialog = chat->findChild<QObject *>(QStringLiteral("scheduleDialog"));
        QVERIFY(field && send && dialog);
        tap(field);
        for (const char c : {'L', 'a'})
            QTest::keyClick(window, c);
        longPress(send);
        QVERIFY2(dialog->property("opened").toBool(), "the dialog stays open after the long press");
        QCOMPARE(field->property("text").toString(), QStringLiteral("La"));
        for (const char *name : {"scheduleHour", "scheduleMinute"}) {
            auto *spin = dialog->findChild<QQuickItem *>(QString::fromLatin1(name));
            QVERIFY(spin);
            for (const char *button : {"up", "down"}) {
                auto *indicator = spin->property(button).value<QObject *>()->property("indicator").value<QQuickItem *>();
                QVERIFY(indicator);
                QVERIFY2(indicator->width() >= 40 && indicator->height() >= 40,
                         qPrintable(QStringLiteral("%1 %2: %3x%4").arg(QLatin1String(name), QLatin1String(button)).arg(indicator->width()).arg(indicator->height())));
            }
        }
        QMetaObject::invokeMethod(dialog, "close");
        QTest::qWait(300);
        field->setProperty("text", QString());
    }

    // The system back of the shell (Kirigami.BackNavigation where Kirigami has it; without it SystemBack only does
    // nothing): what it stands for in the chat list, the chat and the new group. Its signal is emitted directly.
    void systemBackSteps()
    {
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(800);
        auto *listPage = window->property("chatListPage").value<QObject *>();
        QVERIFY(listPage);
        auto *listBack = listPage->findChild<QObject *>(QStringLiteral("listSystemBack"));
        QVERIFY(listBack);
        QVERIFY(!listBack->property("active").toBool());
        QMetaObject::invokeMethod(listPage, "previewSearch", Q_ARG(QVariant, QStringLiteral("Mi")));
        QVERIFY(listBack->property("active").toBool());
        QMetaObject::invokeMethod(listBack, "triggered");
        QVERIFY(!listPage->property("searching").toBool());
        QVERIFY(!listBack->property("active").toBool());

        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, session->threadByTitle(QStringLiteral("Mia"))));
        QTest::qWait(800);
        auto *chat = window->property("chatPage").value<QObject *>();
        QVERIFY(chat);
        // A chat on top: the list's search does not take the back.
        QMetaObject::invokeMethod(listPage, "previewSearch", Q_ARG(QVariant, QStringLiteral("Mi")));
        QVERIFY(!listBack->property("active").toBool());
        QMetaObject::invokeMethod(listPage, "previewSearch", Q_ARG(QVariant, QString()));
        auto *chatBack = chat->findChild<QObject *>(QStringLiteral("chatSystemBack"));
        auto *composer = chat->findChild<QObject *>(QStringLiteral("composerField"));
        QVERIFY(chatBack && composer);
        QVERIFY(!chatBack->property("active").toBool());
        QMetaObject::invokeMethod(chat, "previewSearch", Q_ARG(QVariant, QStringLiteral("Treffpunkt")));
        QVERIFY(chatBack->property("active").toBool());
        QMetaObject::invokeMethod(chatBack, "triggered");
        QVERIFY(!chat->property("searching").toBool());
        QVERIFY(!chatBack->property("active").toBool());
        // A reply being written: back drops it (as Escape in the field does).
        QObject *composerItem = nullptr;
        for (auto *o : chat->findChildren<QObject *>()) {
            if (QByteArray(o->metaObject()->className()).startsWith("Composer_QMLTYPE"))
                composerItem = o;
        }
        QVERIFY(composerItem);
        const QVariantMap quoted{{QStringLiteral("author"), SigmoModels::api()->property("aci")},
                                 {QStringLiteral("author_name"), QStringLiteral("Mia")},
                                 {QStringLiteral("ts"), 1},
                                 {QStringLiteral("body"), QStringLiteral("x")}};
        QMetaObject::invokeMethod(composerItem, "startReply", Q_ARG(QVariant, quoted));
        QVERIFY(chatBack->property("active").toBool());
        QMetaObject::invokeMethod(chatBack, "triggered");
        // Inactive again: no reply left (nor a search).
        QVERIFY(!chatBack->property("active").toBool());

        QMetaObject::invokeMethod(window, "openLayer", Q_ARG(QVariant, QStringLiteral("pages/NewGroupPage.qml")),
                                  Q_ARG(QVariant, QVariantMap()));
        QTest::qWait(500);
        QQuickItem *group = topLayer();
        QVERIFY(group);
        group->setProperty("step", QStringLiteral("details"));
        auto *pageStack = window->property("pageStack").value<QObject *>();
        QMetaObject::invokeMethod(pageStack, "goBack", Q_ARG(QVariant, QVariant()));
        QTest::qWait(300);
        QCOMPARE(topLayer(), group);
        QCOMPARE(group->property("step").toString(), QStringLiteral("members"));
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    // New group, step 2: after "Next" the picture and the name field are there, the field has the focus, and a
    // name makes "Create" available. Adding members to a group: picking someone makes "Add" available.
    void groupNamingStepShowsField()
    {
        QMetaObject::invokeMethod(window, "openLayer", Q_ARG(QVariant, QStringLiteral("pages/NewGroupPage.qml")),
                                  Q_ARG(QVariant, QVariantMap()));
        QTest::qWait(800);
        QQuickItem *page = topLayer();
        QVERIFY(page);
        QQmlListReference actions(page, "actions");
        QCOMPARE(actions.count(), 2);
        QObject *next = actions.at(0);
        QObject *create = actions.at(1);
        auto *list = page->findChild<QQuickItem *>(QStringLiteral("groupContactList"));
        QVERIFY(list);
        QQuickItem *row = nullptr;
        QMetaObject::invokeMethod(list, "itemAtIndex", Q_RETURN_ARG(QQuickItem *, row), Q_ARG(int, 1));
        QVERIFY(row);
        tap(row);
        QQuickItem *nextButton = buttonOf(next);
        QVERIFY(nextButton);
        tap(nextButton);
        QCOMPARE(page->property("step").toString(), QStringLiteral("details"));
        auto *field = page->findChild<QQuickItem *>(QStringLiteral("groupNameField"));
        QVERIFY(field);
        QVERIFY(field->isVisible());
        const QPointF top = field->mapToScene(QPointF(0, 0));
        QVERIFY2(field->width() > 100 && field->height() > 20 && top.y() > 0 && top.y() < window->height(),
                 "the name field is on screen");
        QTRY_VERIFY(field->hasActiveFocus());
        QVERIFY(!create->property("enabled").toBool());
        for (const char c : {'R', 'a', 'd'})
            QTest::keyClick(window, c);
        QVERIFY(create->property("enabled").toBool());
        QVERIFY(buttonOf(create));
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);

        const QString group = session->threadByTitle(QStringLiteral("Wander"));
        const QVariantMap props{{QStringLiteral("addToGroup"), group}};
        QMetaObject::invokeMethod(window, "openLayer", Q_ARG(QVariant, QStringLiteral("pages/NewGroupPage.qml")),
                                  Q_ARG(QVariant, props));
        QTest::qWait(800);
        page = topLayer();
        QVERIFY(page);
        QObject *add = QQmlListReference(page, "actions").at(0);
        QVERIFY(!add->property("enabled").toBool());
        list = page->findChild<QQuickItem *>(QStringLiteral("groupContactList"));
        QVERIFY(list && list->isVisible() && list->height() > 100);
        QMetaObject::invokeMethod(list, "itemAtIndex", Q_RETURN_ARG(QQuickItem *, row), Q_ARG(int, 0));
        QVERIFY(row);
        tap(row);
        QVERIFY(add->property("enabled").toBool());
        QVERIFY(buttonOf(add));
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    // A dialog with text fields and a confirm button ("Send poll"): one tap confirms although the keyboard closes
    // (the window grows) between press and release.
    void dialogConfirmsWithOneTap()
    {
        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, session->threadByTitle(QStringLiteral("Wander"))));
        QTest::qWait(800);
        auto *chat = window->property("chatPage").value<QObject *>();
        QVERIFY(chat);
        simulateKeyboard(true);
        QMetaObject::invokeMethod(chat, "previewComposer", Q_ARG(QVariant, QStringLiteral("poll")));
        QTest::qWait(500);
        QObject *poll = nullptr;
        for (auto *o : window->findChildren<QObject *>()) {
            if (QByteArray(o->metaObject()->className()).startsWith("PollDialog_QMLTYPE") && o->property("opened").toBool())
                poll = o;
        }
        QVERIFY(poll);
        QTRY_COMPARE(window->height(), 520);
        QList<QQuickItem *> fields;
        const std::function<void(QQuickItem *)> collect = [&](QQuickItem *item) {
            if (!item || !item->isVisible())
                return;
            if (item->inherits("QQuickTextField"))
                fields << item;
            for (QQuickItem *child : item->childItems())
                collect(child);
        };
        auto *content = poll->property("contentItem").value<QQuickItem *>();
        collect(content ? content->parentItem() : nullptr);
        std::sort(fields.begin(), fields.end(), [](QQuickItem *a, QQuickItem *b) {
            return a->mapToScene(QPointF(0, 0)).y() < b->mapToScene(QPointF(0, 0)).y();
        });
        QVERIFY(fields.size() >= 3);
        for (int i = 0; i < 3; ++i) {
            tap(fields.at(i));
            QTRY_VERIFY(fields.at(i)->hasActiveFocus());
            QTest::keyClick(window, char('a' + i));
        }
        QCOMPARE(window->height(), 520);
        QObject *send = QQmlListReference(poll, "customFooterActions").at(0);
        QVERIFY(send && send->property("enabled").toBool());
        QQuickItem *button = buttonOf(send);
        QVERIFY(button);
        QSignalSpy created(poll, SIGNAL(create(QString, QVariant, bool)));
        QVERIFY(created.isValid());
        // A real finger moves a little while it rests: that is when a button notices it moved away under it.
        const QPoint pt = centerOf(button);
        QTest::touchEvent(window, touch).press(0, pt, window);
        QTest::qWait(80);
        QTest::touchEvent(window, touch).move(0, pt + QPoint(1, 1), window);
        QTest::qWait(30);
        QTest::touchEvent(window, touch).release(0, pt + QPoint(1, 1), window);
        QTest::qWait(300);
        QVERIFY2(created.count() == 1, "one tap sends the poll");
        QVERIFY(!poll->property("opened").toBool());
        QTRY_COMPARE(window->height(), 920);
        simulateKeyboard(false);
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    // "Copied" and the like: gone soon, and not over the message field.
    void confirmationAboveComposer()
    {
        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, session->threadByTitle(QStringLiteral("Mia"))));
        QTest::qWait(800);
        auto *chat = window->property("chatPage").value<QObject *>();
        QVERIFY(chat);
        auto *field = chat->findChild<QQuickItem *>(QStringLiteral("composerField"));
        QVERIFY(field);
        QMetaObject::invokeMethod(window, "showConfirmation", Q_ARG(QVariant, QStringLiteral("Copied")));
        QObject *tip = find("confirmation");
        QVERIFY(tip);
        QTRY_VERIFY(tip->property("visible").toBool());
        const qreal bottom = tip->property("y").toReal() + tip->property("height").toReal();
        QVERIFY2(bottom <= field->mapToScene(QPointF(0, 0)).y(), "the confirmation is above the message field");
        QTRY_VERIFY_WITH_TIMEOUT(!tip->property("visible").toBool(), 3000);
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    // The page of a chat left with Back stays hidden for the next chat; a wide window (two columns) would show it, so
    // it goes away there.
    void leftChatPageNotShownWide()
    {
        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, session->threadByTitle(QStringLiteral("Mia"))));
        QTest::qWait(800);
        QPointer<QObject> chat = window->property("chatPage").value<QObject *>();
        QVERIFY(chat);
        auto *stack = window->property("pageStack").value<QObject *>();
        QVERIFY(stack);
        QMetaObject::invokeMethod(stack, "goBack", Q_ARG(QVariant, QVariant()));
        QTRY_VERIFY(!window->property("chatPage").value<QObject *>());
        QCOMPARE(window->property("spareChatPage").value<QObject *>(), chat.data());
        QVERIFY(!chat->property("visible").toBool());
        QCOMPARE(stack->property("depth").toInt(), 2);
        window->resize(1280, 800);
        QTRY_COMPARE(stack->property("depth").toInt(), 1);
        QVERIFY(!window->property("spareChatPage").value<QObject *>());
        QTRY_VERIFY(!chat);
        window->resize(415, 920);
        QTest::qWait(300);
    }

    // Last: the phone unlinks this device. The chats stay, read only, with a hint above the list; linking again runs
    // in a layer over them and closes when it worked, without rebuilding the chat list.
    void unlinkedKeepsChatsAndLinksAgain()
    {
        QPointer<QObject> list = window->property("chatListPage").value<QObject *>();
        QVERIFY(list);
        session->unlink();
        QTRY_COMPARE(SigmoModels::api()->accountState(), QStringLiteral("unlinked"));
        QCOMPARE(window->property("shownRoot").toString(), QStringLiteral("chats"));
        QCOMPARE(window->property("chatListPage").value<QObject *>(), list.data());
        QTRY_VERIFY(find("unlinkedBanner")->property("visible").toBool());
        QVERIFY(rowOf("threadList", 0));

        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, session->threadByTitle(QStringLiteral("Mia"))));
        QTRY_VERIFY(window->property("chatPage").value<QObject *>());
        auto *chat = window->property("chatPage").value<QObject *>();
        QVERIFY(!chat->property("canWrite").toBool());
        QVERIFY(chat->property("thread").toMap().value(QStringLiteral("id")).toString().startsWith(QLatin1String("c:")));

        auto *layers = window->property("pageStack").value<QObject *>()->property("layers").value<QObject *>();
        QVERIFY(layers);
        const int baseDepth = layers->property("depth").toInt();
        QVariant page;
        QMetaObject::invokeMethod(window, "setUpAgain", Q_RETURN_ARG(QVariant, page), Q_ARG(QVariant, QStringLiteral("link")),
                                  Q_ARG(QVariant, QVariant()));
        auto *linkPage = page.value<QObject *>();
        QVERIFY(linkPage);
        QCOMPARE(layers->property("depth").toInt(), baseDepth + 1);
        QMetaObject::invokeMethod(linkPage, "start");
        QTRY_COMPARE_WITH_TIMEOUT(SigmoModels::api()->accountState(), QStringLiteral("registered"), 15000);
        QTRY_COMPARE(layers->property("depth").toInt(), baseDepth);
        QCOMPARE(window->property("chatListPage").value<QObject *>(), list.data());
        QVERIFY(!find("unlinkedBanner")->property("visible").toBool());
        QTRY_VERIFY(window->property("chatPage").value<QObject *>()->property("canWrite").toBool());
    }
};

QTEST_MAIN(TestTouch)
#include "tst_touch.moc"

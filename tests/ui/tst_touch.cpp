// SPDX-License-Identifier: AGPL-3.0-or-later
// Touch input on the real QML in the demo mode: a tap opens a chat without any menu, a long press or a right
// click opens the menu; a tap on a person in a group shows that person.
#include "SigmoApi.h"
#include "SigmoModels.h"
#include "demo/DemoSession.h"
#include "platform/Settings.h"

#include <cmath>
#include <functional>

#include <KLocalizedQmlContext>
#include <KLocalizedString>

#include <QFile>
#include <QImage>
#include <QPalette>
#include <QSet>
#include <QJSValue>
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
#include <QTemporaryDir>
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

    // A list property of a QML item (a JS array arrives as QJSValue).
    static QVariantList listOf(QObject *o, const char *name)
    {
        const QVariant v = o->property(name);
        if (v.metaType() == QMetaType::fromType<QJSValue>())
            return v.value<QJSValue>().toVariant().toList();
        return v.toList();
    }

    // Visible items below item that match, through the item tree.
    static void itemsWhere(QQuickItem *item, const std::function<bool(QQuickItem *)> &match, QList<QQuickItem *> &out)
    {
        if (!item || !item->isVisible())
            return;
        if (match(item))
            out << item;
        for (QQuickItem *child : item->childItems())
            itemsWhere(child, match, out);
    }

    QObject *chatPage() const
    {
        return window->property("chatPage").value<QObject *>();
    }

    void openChat(const char *title)
    {
        // From the newest message, as if the chat had just been opened.
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, session->threadByTitle(QString::fromLatin1(title))));
        QTest::qWait(800);
        QTRY_VERIFY(rowOf("messageList", 0));
        // The chat stays at its newest message for a moment after it opened.
        QTest::qWait(800);
    }

    // The first message row on screen (from the newest) that matches.
    QQuickItem *messageRow(const std::function<bool(QQuickItem *)> &match) const
    {
        auto *list = chatPage() ? chatPage()->findChild<QQuickItem *>(QStringLiteral("messageList")) : nullptr;
        for (int i = 0; list && i < 60; ++i) {
            QQuickItem *row = rowOf("messageList", i);
            if (!row || !match(row))
                continue;
            QQuickItem *bubble = bubbleOf(row);
            const QPointF top = bubble->mapToItem(list, QPointF(0, 0));
            if (top.y() >= 0 && top.y() + bubble->height() <= list->height())
                return row;
        }
        return nullptr;
    }

    static QQuickItem *bubbleOf(QQuickItem *row)
    {
        return row ? row->property("bubbleItem").value<QQuickItem *>() : nullptr;
    }

    QObject *composerOf(QObject *chat) const
    {
        for (auto *o : chat->findChildren<QObject *>()) {
            if (QByteArray(o->metaObject()->className()).startsWith("Composer_QMLTYPE"))
                return o;
        }
        return nullptr;
    }

    // Brings a row of the open chat to the middle of the list.
    void scrollTo(int row)
    {
        auto *list = chatPage()->findChild<QQuickItem *>(QStringLiteral("messageList"));
        list->setProperty("followNewest", false);
        QMetaObject::invokeMethod(list, "positionViewAtIndex", Q_ARG(int, row), Q_ARG(int, 1 /* ListView.Center */));
        QTest::qWait(300);
    }

    void tapAt(const QPoint &pt)
    {
        QTest::touchEvent(window, touch).press(0, pt, window);
        QTest::qWait(80);
        QTest::touchEvent(window, touch).release(0, pt, window);
        QTest::qWait(300);
    }

    QQuickItem *focusPart(const char *name) const
    {
        QList<QQuickItem *> out;
        itemsNamed(window->contentItem(), QString::fromLatin1(name), out);
        return out.value(0);
    }

    // The open message menu: bubble, reactions and card inside the window, none over another.
    void checkMenuPlacement(const QString &what)
    {
        const QRectF win(0, 0, window->width(), window->height());
        QList<QPair<QString, QRectF>> parts;
        for (const char *name : {"focusBubble", "focusReactions", "focusCard"}) {
            QQuickItem *part = focusPart(name);
            if (!part)
                continue;
            const QRectF r = part->mapRectToScene(QRectF(0, 0, part->width(), part->height()));
            QVERIFY2(r.width() > 0 && r.height() > 0, qPrintable(what + QLatin1Char(' ') + QString::fromLatin1(name) + QStringLiteral(" is empty")));
            QVERIFY2(win.adjusted(-0.5, -0.5, 0.5, 0.5).contains(r),
                     qPrintable(QStringLiteral("%1: %2 (%3,%4 %5x%6) leaves the window").arg(what, QString::fromLatin1(name))
                                    .arg(r.x()).arg(r.y()).arg(r.width()).arg(r.height())));
            parts.append({QString::fromLatin1(name), r});
        }
        QVERIFY2(parts.size() >= 2, qPrintable(what + QStringLiteral(": bubble and card")));
        for (int i = 0; i < parts.size(); ++i) {
            for (int j = i + 1; j < parts.size(); ++j) {
                const QRectF overlap = parts[i].second.intersected(parts[j].second);
                QVERIFY2(overlap.width() < 1 || overlap.height() < 1,
                         qPrintable(QStringLiteral("%1: %2 covers %3").arg(what, parts[i].first, parts[j].first)));
            }
        }
        // The card shows at least a few rows (or all of it).
        QQuickItem *card = focusPart("focusCard");
        QVERIFY2(card->height() >= std::min<qreal>(card->implicitHeight(), 100) - 1, qPrintable(what + QStringLiteral(": card too small")));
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

    // A tap on a message opens its menu over the dimmed chat; Escape closes it. A tap beside the bubble does nothing.
    void tapOnMessageOpensMenu()
    {
        openChat("Mia");
        QQuickItem *row = messageRow([](QQuickItem *r) {
            return r->property("kind").toString() == QLatin1String("text") && listOf(r, "attachments").isEmpty()
                && !r->property("body").toString().contains(QLatin1String("://")) && !r->property("outgoing").toBool();
        });
        QVERIFY(row);
        tap(bubbleOf(row));
        QVERIFY2(opened("messageMenu"), "a tap on the message opens its menu");
        QVERIFY(focusPart("focusBubble"));
        QVERIFY(focusPart("focusCard"));
        QTest::keyClick(window, Qt::Key_Escape);
        QTest::qWait(300);
        QVERIFY(!opened("messageMenu"));
        QVERIFY(focusPart("focusBubble") == nullptr);

        // Beside an incoming bubble, near the right edge of the row.
        auto *bubble = bubbleOf(row);
        const QPointF right = bubble->mapToScene(QPointF(bubble->width(), bubble->height() / 2));
        QVERIFY(right.x() < window->width() - 40);
        tapAt(QPoint(window->width() - 20, int(right.y())));
        QVERIFY2(!opened("messageMenu"), "a tap beside the bubble does nothing");
    }

    // Swiping a message to the left still replies, without the menu.
    void swipeRepliesWithoutMenu()
    {
        QQuickItem *row = messageRow([](QQuickItem *r) {
            return r->property("kind").toString() == QLatin1String("text") && listOf(r, "attachments").isEmpty();
        });
        QVERIFY(row);
        auto *chat = chatPage();
        QObject *composer = composerOf(chat);
        QVERIFY(composer);
        QVERIFY(composer->property("replyTo").isNull() || !composer->property("replyTo").value<QVariantMap>().size());
        QPoint pt = centerOf(bubbleOf(row));
        QTest::touchEvent(window, touch).press(0, pt, window);
        for (int i = 0; i < 12; ++i) {
            QTest::qWait(16);
            pt.rx() -= 9;
            QTest::touchEvent(window, touch).move(0, pt, window);
        }
        QTest::qWait(16);
        QTest::touchEvent(window, touch).release(0, pt, window);
        QTest::qWait(400);
        QVERIFY2(!opened("messageMenu"), "a swipe does not open the menu");
        QVERIFY2(composer->property("replyTo").value<QVariantMap>().size() > 0, "a swipe to the left replies");
        QMetaObject::invokeMethod(composer, "cancel");
        QTest::qWait(100);
    }

    // A tap that stops the scrolling list only stops it.
    void tapStopsScrollingOnly()
    {
        openChat("Wander");
        auto *list = chatPage()->findChild<QQuickItem *>(QStringLiteral("messageList"));
        QVERIFY(list);
        QPoint pt(window->width() / 2, int(window->height() * 0.3));
        QTest::touchEvent(window, touch).press(0, pt, window);
        for (int i = 0; i < 8; ++i) {
            QTest::qWait(10);
            pt.ry() += 45;
            QTest::touchEvent(window, touch).move(0, pt, window);
        }
        QTest::touchEvent(window, touch).release(0, pt, window);
        QTest::qWait(30);
        QVERIFY2(list->property("moving").toBool(), "the list scrolls on after the flick");
        QQuickItem *row = messageRow([](QQuickItem *r) { return r->property("actionable").toBool(); });
        QVERIFY(row);
        const QPoint at = centerOf(bubbleOf(row));
        QTest::touchEvent(window, touch).press(0, at, window);
        QTest::qWait(60);
        QTest::touchEvent(window, touch).release(0, at, window);
        QTest::qWait(400);
        QVERIFY2(!opened("messageMenu"), "the tap only stopped the list");
    }

    // A picture and a link in a message keep their own tap: the viewer, the person; no menu.
    void picturesAndLinksKeepTheirTap()
    {
        openChat("Wander");
        QQuickItem *photo = nullptr;
        for (int i = 0; i < 40 && !photo; ++i) {
            QQuickItem *row = rowOf("messageList", i);
            if (!row || listOf(row, "images").isEmpty())
                continue;
            scrollTo(i);
            row = rowOf("messageList", i);
            QList<QQuickItem *> images;
            itemsWhere(row, [](QQuickItem *it) { return it->inherits("QQuickImage") && it->width() > 100; }, images);
            photo = images.value(0);
        }
        QVERIFY(photo);
        tap(photo);
        QQuickItem *viewer = topLayer();
        QVERIFY2(viewer && QByteArray(viewer->metaObject()->className()).startsWith("ImageViewerPage"), "a tap on a picture opens the viewer");
        QVERIFY2(!opened("messageMenu"), "a tap on a picture does not open the menu");
        auto *pageStack = window->property("pageStack").value<QObject *>();
        QMetaObject::invokeMethod(pageStack->property("layers").value<QObject *>(), "clear");
        QTest::qWait(500);
        QVERIFY(!topLayer());

        // A mention of someone else ("@Ben Schulz") is a link: it shows the person.
        QPoint link;
        for (int i = 0; i < 40 && link.isNull(); ++i) {
            QQuickItem *row = rowOf("messageList", i);
            if (!row || listOf(row, "mentions").isEmpty())
                continue;
            scrollTo(i);
            row = rowOf("messageList", i);
            QList<QQuickItem *> labels;
            itemsWhere(row, [](QQuickItem *it) { return it->inherits("QQuickText"); }, labels);
            for (auto *label : std::as_const(labels)) {
                for (int y = 2; y < label->height() && link.isNull(); y += 4) {
                    for (int x = 2; x < label->width() && link.isNull(); x += 4) {
                        QString href;
                        QMetaObject::invokeMethod(label, "linkAt", Q_RETURN_ARG(QString, href), Q_ARG(qreal, x), Q_ARG(qreal, y));
                        if (href.startsWith(QLatin1String("mention:")) && href.mid(8) != SigmoModels::api()->property("aci").toString())
                            link = label->mapToScene(QPointF(x + 2, y)).toPoint();
                    }
                }
            }
        }
        QVERIFY(!link.isNull());
        tapAt(link);
        QQuickItem *person = topLayer();
        QVERIFY2(person && person->property("threadId").toString().startsWith(QLatin1String("c:")), "a tap on a mention shows the person");
        QVERIFY2(!opened("messageMenu"), "a tap on a link does not open the menu");
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    // A tap on the reactions shows who reacted; it changes no reaction.
    void reactionsShowWhoReacted()
    {
        openChat("Wander");
        // The newest message with reactions, from the model (its row may not be built yet).
        auto *list = chatPage()->findChild<QQuickItem *>(QStringLiteral("messageList"));
        auto *model = list->property("model").value<QObject *>();
        int index = -1;
        for (int i = 0; i < 60 && index < 0; ++i) {
            QVariantMap m;
            QMetaObject::invokeMethod(model, "get", Q_RETURN_ARG(QVariantMap, m), Q_ARG(int, i));
            if (!m.value(QStringLiteral("reactions")).toList().isEmpty())
                index = i;
        }
        QVERIFY(index >= 0);
        scrollTo(index);
        QQuickItem *row = rowOf("messageList", index);
        QVERIFY(row);
        const QVariantList before = listOf(row, "reactions");
        int people = 0;
        for (const auto &r : before)
            people += r.toMap().value(QStringLiteral("authors")).toList().size();
        QList<QQuickItem *> pills;
        itemsNamed(row, QStringLiteral("reactionPill"), pills);
        QVERIFY(!pills.isEmpty());
        tap(pills.first());
        QVERIFY(opened("messageMenu"));
        auto *menu = find("messageMenu")->property("item").value<QObject *>();
        QVERIFY(menu && menu->property("showingReactions").toBool());
        auto *reactors = qobject_cast<QQuickItem *>(focusPart("reactorList"));
        QVERIFY(reactors);
        QCOMPARE(reactors->property("count").toInt(), people);
        QTRY_VERIFY(reactors->height() >= reactors->property("implicitHeight").toReal() - 1 || reactors->height() > 100);
        // A tab per emoji besides "all".
        QList<QQuickItem *> tabs;
        itemsNamed(window->contentItem(), QStringLiteral("reactionTab"), tabs);
        QCOMPARE(tabs.size(), before.size() + 1);
        tap(tabs.last());
        QCOMPARE(reactors->property("count").toInt(), before.last().toMap().value(QStringLiteral("authors")).toList().size());
        QTest::keyClick(window, Qt::Key_Escape);
        QTest::qWait(300);
        QCOMPARE(listOf(rowOf("messageList", index), "reactions"), before);
    }

    // A long press selects; taps then select and deselect; back and the X end the selection. Delete offers "for
    // everyone" only while every selected message is our own and recent.
    void longPressSelects()
    {
        openChat("Mia");
        auto *chat = chatPage();
        const qint64 now = QDateTime::currentMSecsSinceEpoch();
        QQuickItem *own = messageRow([now](QQuickItem *r) {
            return r->property("actionable").toBool() && r->property("outgoing").toBool() && !r->property("deleted").toBool()
                && now - r->property("timestamp").toLongLong() < 23 * 3600 * 1000;
        });
        QQuickItem *theirs = messageRow([](QQuickItem *r) {
            return r->property("actionable").toBool() && !r->property("outgoing").toBool() && listOf(r, "attachments").isEmpty();
        });
        QVERIFY(own && theirs);
        longPress(bubbleOf(own));
        QVERIFY2(!opened("messageMenu"), "a long press does not open the menu");
        QCOMPARE(chat->property("selection").toList().size(), 1);
        QVERIFY(own->property("checked").toBool());
        auto *count = chat->findChild<QQuickItem *>(QStringLiteral("selectionCount"));
        auto *end = chat->findChild<QQuickItem *>(QStringLiteral("endSelectionButton"));
        QVERIFY(end && end->isVisible() && count && count->isVisible());

        // Own and recent only: for everyone and for me.
        auto *deleteButton = chat->findChild<QQuickItem *>(QStringLiteral("deleteSelectionButton"));
        QVERIFY(deleteButton && deleteButton->isVisible());
        tap(deleteButton);
        QVERIFY(opened("deleteDialog"));
        auto *dialog = find("deleteDialog")->property("item").value<QObject *>();
        QVERIFY(dialog->property("forEveryone").toBool());
        QVERIFY(buttonOf(find("deleteForEveryone")));
        QVERIFY(buttonOf(find("deleteForMe")));
        closePopup("deleteDialog");

        // With someone else's message: for me only.
        tap(bubbleOf(theirs));
        QCOMPARE(chat->property("selection").toList().size(), 2);
        QVERIFY(!opened("messageMenu"));
        tap(deleteButton);
        QVERIFY(opened("deleteDialog"));
        QVERIFY(!dialog->property("forEveryone").toBool());
        QVERIFY(!buttonOf(find("deleteForEveryone")));
        QVERIFY(buttonOf(find("deleteForMe")));
        closePopup("deleteDialog");
        QCOMPARE(chat->property("selection").toList().size(), 2);

        // A tap deselects; swiping is off while selecting.
        tap(bubbleOf(theirs));
        QCOMPARE(chat->property("selection").toList().size(), 1);
        QVERIFY(!theirs->property("checked").toBool());

        // The system back ends the selection first.
        auto *chatBack = chat->findChild<QObject *>(QStringLiteral("chatSystemBack"));
        QVERIFY(chatBack->property("active").toBool());
        QMetaObject::invokeMethod(chatBack, "triggered");
        QCOMPARE(chat->property("selection").toList().size(), 0);
        QVERIFY(!end->isVisible());
        QVERIFY(!chatBack->property("active").toBool());

        // The X ends it too.
        longPress(bubbleOf(theirs));
        QCOMPARE(chat->property("selection").toList().size(), 1);
        QVERIFY(end->isVisible());
        tap(end);
        QCOMPARE(chat->property("selection").toList().size(), 0);
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    // The menu stays inside the window and its parts do not cover each other: on the newest, a middle and the
    // topmost message on screen, on who reacted, upright, lying and small, and after turning the phone.
    void menuFitsWindow()
    {
        const QList<QSize> sizes{{415, 920}, {920, 415}, {360, 560}};
        for (const QSize &size : sizes) {
            window->resize(size);
            QTest::qWait(400);
            for (const char *title : {"Mia", "Wander"}) {
                openChat(title);
                auto *chat = chatPage();
                for (const char *which : {"newest", "middle", "oldest"}) {
                    QMetaObject::invokeMethod(chat, "previewMenu", Q_ARG(QVariant, false), Q_ARG(QVariant, QString::fromLatin1(which)));
                    QTRY_VERIFY(opened("messageMenu"));
                    QTest::qWait(300);
                    checkMenuPlacement(QStringLiteral("%1 %2x%3 %4").arg(QString::fromLatin1(title)).arg(size.width()).arg(size.height()).arg(QString::fromLatin1(which)));
                    closePopup("messageMenu");
                }
            }
            QMetaObject::invokeMethod(chatPage(), "previewReactions");
            QTRY_VERIFY(opened("messageMenu"));
            QTest::qWait(300);
            checkMenuPlacement(QStringLiteral("reactions %1x%2").arg(size.width()).arg(size.height()));
            // Turned while open.
            window->resize(size.transposed());
            QTest::qWait(600);
            if (opened("messageMenu"))
                checkMenuPlacement(QStringLiteral("reactions turned to %1x%2").arg(size.height()).arg(size.width()));
            closePopup("messageMenu");
            QMetaObject::invokeMethod(window, "closeThread");
            QTest::qWait(300);
        }
        window->resize(415, 920);
        QTest::qWait(400);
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

    // Files chosen to send: pictures as small previews (a tap shows one large), other files by name; the X takes a file
    // out again.
    void chosenPicturesArePreviewed()
    {
        openChat("Mia");
        auto *chat = chatPage();
        QObject *composer = composerOf(chat);
        QVERIFY(composer);
        const QString dir = QStandardPaths::writableLocation(QStandardPaths::TempLocation);
        QImage image(800, 600, QImage::Format_RGB32);
        image.fill(Qt::darkCyan);
        const QString picture = dir + QStringLiteral("/tst-touch-photo.png");
        QVERIFY(image.save(picture));
        const QString doc = dir + QStringLiteral("/tst-touch-notes.txt");
        QFile f(doc);
        QVERIFY(f.open(QIODevice::WriteOnly));
        f.write("notes");
        f.close();
        const QVariant chosen = QStringList{picture, doc};
        QMetaObject::invokeMethod(composer, "previewAttachments", Q_ARG(QVariant, chosen));
        QList<QQuickItem *> tiles;
        QTRY_VERIFY((tiles.clear(), itemsNamed(window->contentItem(), QStringLiteral("attachmentTile"), tiles), tiles.size() == 2));
        std::sort(tiles.begin(), tiles.end(), [](QQuickItem *a, QQuickItem *b) { return a->property("index").toInt() < b->property("index").toInt(); });
        QVERIFY(tiles[0]->property("picture").toBool());
        QVERIFY(!tiles[1]->property("picture").toBool());
        // The picture's preview has loaded.
        QList<QQuickItem *> thumbs;
        QTRY_VERIFY((thumbs.clear(), itemsWhere(tiles[0], [](QQuickItem *it) { return it->inherits("QQuickImage") && it->property("status").toInt() == 1; }, thumbs), !thumbs.isEmpty()));

        tap(tiles[0]);
        QQuickItem *viewer = topLayer();
        QVERIFY2(viewer && viewer->property("source").toString() == picture, "a tap on the preview shows the picture large");
        auto *pageStack = window->property("pageStack").value<QObject *>();
        QMetaObject::invokeMethod(pageStack->property("layers").value<QObject *>(), "clear");
        QTest::qWait(500);
        QVERIFY(!topLayer());
        QCOMPARE(composer->property("attachments").toStringList(), (QStringList{picture, doc}));

        // A tap on the document does nothing; its X takes it out.
        tap(tiles[1]);
        QVERIFY(!topLayer());
        QList<QQuickItem *> removes;
        itemsNamed(tiles[1], QStringLiteral("removeAttachment"), removes);
        QCOMPARE(removes.size(), 1);
        tap(removes.first());
        QCOMPARE(composer->property("attachments").toStringList(), QStringList{picture});
        QMetaObject::invokeMethod(composer, "previewAttachments", Q_ARG(QVariant, QStringList()));
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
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

    // A chat page that is built with its messages already there shows them, the newest one with a gap to the input field.
    void newPageShowsNewestMessage()
    {
        QSet<QString> chats;
        for (const auto &t : session->core()->query({{QStringLiteral("q"), QStringLiteral("threads")}}).toArray())
            chats << t.toObject().value(QLatin1String("id")).toString();
        QVERIFY(chats.size() > 5);
        QStringList wrong;
        for (const QString &chat : std::as_const(chats)) {
            QMetaObject::invokeMethod(window, "closeThread");
            QTest::qWait(50);
            QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, chat));
            QTest::qWait(1300);
            auto *list = chatPage()->findChild<QQuickItem *>(QStringLiteral("messageList"));
            if (list->property("count").toInt() == 0)
                continue;
            QQuickItem *row = rowOf("messageList", 0);
            const qreal gap = row ? list->height() - row->mapToItem(list, QPointF(0, row->height())).y() : -1000;
            if (gap < 2 || gap > 20)
                wrong << QStringLiteral("%1: %2").arg(SigmoModels::api()->thread(chat).value(QStringLiteral("title")).toString()).arg(gap);
        }
        QVERIFY2(wrong.isEmpty(), qPrintable(wrong.join(QStringLiteral(", "))));
        QMetaObject::invokeMethod(window, "closeThread");
        QTest::qWait(300);
    }

    // Lists at their beginning stay there when something arrives above the first row.
    void listsStayAtBeginning()
    {
        auto *chats = qobject_cast<QQuickItem *>(find("threadList"));
        QVERIFY(chats);
        // Short enough to scroll.
        window->resize(415, 520);
        QMetaObject::invokeMethod(chats, "positionViewAtBeginning");
        QTest::qWait(300);
        QVERIFY(chats->property("atYBeginning").toBool());
        for (const char *title : {"Lena", "Mia"}) {
            SigmoModels::api()->sendMessage(session->threadByTitle(QString::fromLatin1(title)), QStringLiteral("Bis gleich"));
            QTest::qWait(900);
            QVERIFY2(chats->property("atYBeginning").toBool(), title);
        }

        QMetaObject::invokeMethod(window, "openLayer", Q_ARG(QVariant, QStringLiteral("pages/NewChatPage.qml")), Q_ARG(QVariant, QVariant()));
        QTest::qWait(800);
        QQuickItem *page = topLayer();
        QVERIFY(page);
        auto *people = page->findChild<QQuickItem *>(QStringLiteral("newChatList"));
        QVERIFY(people);
        QVERIFY(people->property("atYBeginning").toBool());
        session->settings()->setAddressBookEnabled(true);
        QTest::qWait(900);
        QVERIFY2(people->property("atYBeginning").toBool(), "the phone book arrived");
        // The heading of the list grows.
        page->setProperty("notFound", true);
        QTest::qWait(500);
        QVERIFY2(people->property("atYBeginning").toBool(), "the note above the list");
        session->settings()->setAddressBookEnabled(false);
        QMetaObject::invokeMethod(window->property("pageStack").value<QObject *>()->property("layers").value<QObject *>(), "clear");
        window->resize(415, 920);
        QTest::qWait(500);
    }

    // Text and symbols in the accent are readable on the background, a bubble and an area tinted with the accent.
    void accentIsReadable()
    {
        QObject *style = engine->singletonInstance<QObject *>("org.sigmo.ui", "Style");
        QVERIFY(style);
        const auto luminance = [](const QColor &c) {
            const auto linear = [](double v) { return v <= 0.03928 ? v / 12.92 : std::pow((v + 0.055) / 1.055, 2.4); };
            return 0.2126 * linear(c.redF()) + 0.7152 * linear(c.greenF()) + 0.0722 * linear(c.blueF());
        };
        const auto mix = [](const QColor &a, const QColor &b, float t) {
            return QColor::fromRgbF(a.redF() + (b.redF() - a.redF()) * t, a.greenF() + (b.greenF() - a.greenF()) * t, a.blueF() + (b.blueF() - a.blueF()) * t);
        };
        QTemporaryDir dir;
        const QPalette before = QGuiApplication::palette();
        for (const bool dark : {true, false}) {
            const QColor back(dark ? QStringLiteral("#202326") : QStringLiteral("#eff0f1"));
            const QColor front(dark ? QStringLiteral("#fcfcfc") : QStringLiteral("#232629"));
            // The theme of the style follows the color scheme of the application.
            const QString scheme = dir.filePath(dark ? QStringLiteral("dark.colors") : QStringLiteral("light.colors"));
            {
                QFile file(scheme);
                QVERIFY(file.open(QIODevice::WriteOnly));
                for (const char *set : {"Window", "View"})
                    file.write(QStringLiteral("[Colors:%1]\nBackgroundNormal=%2\nForegroundNormal=%3\n").arg(QLatin1String(set), back.name(), front.name()).toUtf8());
            }
            qApp->setProperty("KDE_COLOR_SCHEME_PATH", scheme);
            QGuiApplication::setPalette(QPalette(back));
            QTRY_COMPARE(style->property("dark").toBool(), dark);
            const QColor text = style->property("accentText").value<QColor>();
            const QColor accent = style->property("accent").value<QColor>();
            for (const QColor &area : {back, mix(back, front, 0.075f), mix(back, accent, 0.2f)}) {
                const double a = luminance(text) + 0.05, b = luminance(area) + 0.05;
                QVERIFY2(std::max(a, b) / std::min(a, b) >= 4.5, qPrintable(area.name()));
            }
        }
        qApp->setProperty("KDE_COLOR_SCHEME_PATH", QVariant());
        QGuiApplication::setPalette(before);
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

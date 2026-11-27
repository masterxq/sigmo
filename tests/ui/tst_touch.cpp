// SPDX-License-Identifier: AGPL-3.0-or-later
// Touch input on the real QML against MockCore: a tap opens a chat without any menu, a long press or a right
// click opens the menu.
#include "MockCore.h"
#include "SigmoApi.h"
#include "SigmoModels.h"

#include <KLocalizedQmlContext>
#include <KLocalizedString>

#include <QJsonArray>
#include <QPointingDevice>
#include <QQmlApplicationEngine>
#include <QQmlExtensionPlugin>
#include <QQuickItem>
#include <QQuickStyle>
#include <QQuickWindow>
#include <QStandardPaths>
#include <QTest>

Q_IMPORT_QML_PLUGIN(org_sigmo_uiPlugin)

class TestTouch : public QObject
{
    Q_OBJECT

    MockCore *core = nullptr;
    QQmlApplicationEngine *engine = nullptr;
    QQuickWindow *window = nullptr;
    QPointingDevice *touch = nullptr;

    QObject *find(const char *name) const
    {
        return window->findChild<QObject *>(QString::fromLatin1(name));
    }

    // Visible delegate of a ListView found by object name.
    QQuickItem *rowOf(const char *listName, int row) const
    {
        QObject *list = find(listName);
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

private Q_SLOTS:
    void initTestCase()
    {
        if (qEnvironmentVariableIsEmpty("QT_QUICK_CONTROLS_STYLE"))
            QQuickStyle::setStyle(QStringLiteral("org.kde.breeze"));
        QCoreApplication::setOrganizationName(QStringLiteral("sigmo-test"));
        QCoreApplication::setApplicationName(QStringLiteral("tst_touch"));
        QStandardPaths::setTestModeEnabled(true);
        KLocalizedString::setApplicationDomain("sigmo");
        core = new MockCore(MockCore::StartState::Registered, this);
        SigmoModels::initialize(core);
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
};

QTEST_MAIN(TestTouch)
#include "tst_touch.moc"

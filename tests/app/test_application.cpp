// SPDX-License-Identifier: AGPL-3.0-or-later
// Window life cycle of Application with the real QML (sample data, offscreen): visibility of the first window,
// engine release after the grace period, and a rebuilt engine that still sees the Sigmo singleton.
#include "Application.h"
#include "MockCore.h"
#include "SigmoApi.h"
#include "SigmoModels.h"

#include <KLocalizedQmlContext>
#include <KLocalizedString>
#include <QJsonArray>
#include <QQmlApplicationEngine>
#include <QQmlExtensionPlugin>
#include <QQuickWindow>
#include <QSignalSpy>
#include <QTemporaryDir>
#include <QTest>

Q_IMPORT_QML_PLUGIN(org_sigmo_uiPlugin)

using namespace std::chrono_literals;
using namespace Qt::StringLiterals;

namespace
{
QStringList g_problems;
QtMessageHandler g_previous = nullptr;

void messageHandler(QtMsgType type, const QMessageLogContext &ctx, const QString &msg)
{
    if (type != QtDebugMsg && type != QtInfoMsg
        && (msg.contains("org/sigmo/ui"_L1) || msg.contains("Singleton"_L1) || msg.contains("is not available"_L1))
        && !msg.contains("not placed in the graphics scene"_L1)) {
        g_problems << msg;
    }
    if (g_previous)
        g_previous(type, ctx, msg);
}
}

class TestApplication : public QObject
{
    Q_OBJECT

private:
    QTemporaryDir m_dir;
    MockCore *m_core = nullptr;
    SigmoApi *m_api = nullptr;

    Application::Ui ui() const
    {
        Application::Ui ui;
        ui.module = u"org.sigmo.ui"_s;
        ui.component = u"Main"_s;
        ui.prepare = [](QQmlApplicationEngine &engine) {
            KLocalization::setupLocalizedContext(&engine);
            SigmoModels::registerImageProviders(&engine);
        };
        return ui;
    }

    QString firstThread() const
    {
        const QJsonArray threads = m_core->query({{u"q"_s, u"threads"_s}}).toArray();
        return threads.isEmpty() ? QString() : threads.first().toObject().value(u"id").toString();
    }

    // Shows and hides the window until the engine is released (at most a few rounds).
    static bool cycleUntilReleased(Application &app)
    {
        for (int round = 0; round < 3; ++round) {
            app.showWindow();
            if (!app.window())
                return false;
            QTest::qWait(50);
            app.window()->hide();
            if (QTest::qWaitFor([&] { return !app.hasEngine(); }, 1000))
                return true;
        }
        return false;
    }

private Q_SLOTS:
    void initTestCase()
    {
        g_previous = qInstallMessageHandler(messageHandler);
        KLocalizedString::setApplicationDomain("sigmo");
        m_core = new MockCore(MockCore::StartState::Registered, this);
        m_api = SigmoModels::initialize(m_core, nullptr);
        QVERIFY(m_api);
        QVERIFY(m_dir.isValid());
        m_api->setUiSettingsLocation(QUrl::fromLocalFile(m_dir.filePath(u"ui.conf"_s)));
        QVERIFY(!firstThread().isEmpty());
    }

    void init()
    {
        g_problems.clear();
    }

    void cleanup()
    {
        QVERIFY2(g_problems.isEmpty(), qPrintable(g_problems.join(u'\n')));
    }

    // The main component is visible as soon as it is loaded (Kirigami windows default to visible); the
    // application must notice that, so closing the window releases the engine later.
    void firstWindowIsSeen()
    {
        Application app(ui());
        app.setEngineGracePeriod(10ms);
        QSignalSpy visible(&app, &Application::windowVisibleChanged);
        app.showWindow();
        QVERIFY(app.window());
        QVERIFY(app.window()->isVisible());
        QVERIFY(app.windowVisible());
        QCOMPARE(visible.count(), 1);
        QCOMPARE(visible.first().first().toBool(), true);

        app.window()->hide();
        QCOMPARE(visible.count(), 2);
        QCOMPARE(visible.last().first().toBool(), false);
        QVERIFY(!app.windowVisible());
        QTRY_VERIFY_WITH_TIMEOUT(!app.hasEngine(), 1000);
    }

    // A rebuilt engine sees the same Sigmo singleton; the page reads account state from it.
    void singletonAfterRebuild()
    {
        Application app(ui());
        app.setEngineGracePeriod(10ms);
        QVERIFY(cycleUntilReleased(app));
        QVERIFY(SigmoModels::api() == m_api);

        app.showWindow();
        QVERIFY(app.window());
        QTest::qWait(100);
        // Bindings of the new engine follow the singleton.
        m_api->setActiveThread(u"c:probe"_s);
        QCOMPARE(app.window()->property("currentThread").toString(), u"c:probe"_s);
        m_api->setActiveThread(QString());

        // And again: a second rebuild works the same way.
        QVERIFY(cycleUntilReleased(app));
        app.showWindow();
        QTest::qWait(100);
    }

    // Notification -> open chat -> focus the input, with a fresh engine.
    void openThreadAfterRebuild()
    {
        Application app(ui());
        app.setEngineGracePeriod(10ms);
        QVERIFY(cycleUntilReleased(app));
        QCOMPARE(m_api->activeThread(), QString());

        const QString thread = firstThread();
        QSignalSpy focus(m_api, &SigmoApi::composerFocusRequested);
        app.openThread(thread);
        QMetaObject::invokeMethod(m_api, "focusComposer", Qt::QueuedConnection, Q_ARG(QString, thread));
        QTRY_COMPARE(m_api->activeThread(), thread);
        QTRY_COMPARE(focus.count(), 1);
        QVERIFY(app.windowVisible());
    }
};

QTEST_MAIN(TestApplication)
#include "test_application.moc"

// SPDX-License-Identifier: AGPL-3.0-or-later
// Voice messages in the composer, by touch on the real QML in the demo mode: hold to record and release to send,
// slide left to cancel, tap to record without holding. The recorder takes a generated tone instead of the microphone
// (SIGMO_VOICE_SOURCE=tone) and encodes it as a real recording would be.
#include "SigmoApi.h"
#include "SigmoModels.h"
#include "bridge/CoreBackend.h"
#include "demo/DemoSession.h"

#include <KLocalizedQmlContext>
#include <KLocalizedString>

#include <QDir>
#include <QFile>
#include <QJsonArray>
#include <QJsonObject>
#include <QPointingDevice>
#include <QQmlApplicationEngine>
#include <QQmlExtensionPlugin>
#include <QQuickItem>
#include <QQuickStyle>
#include <QQuickWindow>
#include <QStandardPaths>
#include <QTest>

Q_IMPORT_QML_PLUGIN(org_sigmo_uiPlugin)

class TestVoice : public QObject
{
    Q_OBJECT

    DemoSession *session = nullptr;
    QQmlApplicationEngine *engine = nullptr;
    QQuickWindow *window = nullptr;
    QPointingDevice *touch = nullptr;
    QString thread;

    QQuickItem *item(const char *name) const
    {
        auto *chat = window->property("chatPage").value<QObject *>();
        return chat ? chat->findChild<QQuickItem *>(QString::fromLatin1(name)) : nullptr;
    }
    QPoint centerOf(QQuickItem *i) const
    {
        return i->mapToScene(QPointF(i->width() / 2, i->height() / 2)).toPoint();
    }
    void tap(QQuickItem *i)
    {
        const QPoint pt = centerOf(i);
        QTest::touchEvent(window, touch).press(0, pt, window);
        QTest::qWait(80);
        QTest::touchEvent(window, touch).release(0, pt, window);
        QTest::qWait(200);
    }
    QJsonArray messages() const
    {
        return session->core()
            ->query(QJsonObject{{QStringLiteral("q"), QStringLiteral("messages")}, {QStringLiteral("thread"), thread}, {QStringLiteral("limit"), 500}})
            .toArray();
    }
    QString voiceDir() const
    {
        return session->core()->query(QJsonObject{{QStringLiteral("q"), QStringLiteral("paths")}}).toObject().value(QLatin1String("attachments")).toString()
            + QStringLiteral("/voice");
    }
    QStringList recordings() const
    {
        return QDir(voiceDir()).entryList(QDir::Files);
    }

private Q_SLOTS:
    void initTestCase()
    {
        if (qEnvironmentVariableIsEmpty("QT_QUICK_CONTROLS_STYLE"))
            QQuickStyle::setStyle(QStringLiteral("org.kde.breeze"));
        QCoreApplication::setOrganizationName(QStringLiteral("sigmo-test"));
        QCoreApplication::setApplicationName(QStringLiteral("tst_voice"));
        QStandardPaths::setTestModeEnabled(true);
        KLocalizedString::setApplicationDomain("sigmo");
        QCOMPARE(qEnvironmentVariable("SIGMO_VOICE_SOURCE"), QStringLiteral("tone"));
        session = new DemoSession({}, this);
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
        thread = session->threadByTitle(QStringLiteral("Mia"));
        QVERIFY(!thread.isEmpty());
        QMetaObject::invokeMethod(window, "openThread", Q_ARG(QVariant, thread));
        QTest::qWait(800);
        QVERIFY(item("voiceButton"));
    }

    // With text in the field the send button is there, without it the voice message button.
    void buttonFollowsText()
    {
        auto *field = item("composerField");
        QVERIFY(item("voiceButton")->isVisible());
        QVERIFY(!item("sendButton")->isVisible());
        field->setProperty("text", QStringLiteral("x"));
        QVERIFY(!item("voiceButton")->isVisible());
        QVERIFY(item("sendButton")->isVisible());
        field->setProperty("text", QString());
        QVERIFY(item("voiceButton")->isVisible());
    }

    void holdAndReleaseSends()
    {
        const int before = messages().size();
        auto *mic = item("voiceButton");
        const QPoint pt = centerOf(mic);
        QTest::touchEvent(window, touch).press(0, pt, window);
        QTRY_VERIFY(item("voiceDuration")->isVisible());
        QVERIFY(!item("composerField")->isVisible());
        QTest::qWait(1700);
        QTest::touchEvent(window, touch).release(0, pt, window);
        QTRY_COMPARE(messages().size(), before + 1);
        QTRY_VERIFY(item("composerField")->isVisible());

        const QJsonObject msg = messages().last().toObject();
        QVERIFY(msg.value(QLatin1String("outgoing")).toBool());
        const QJsonArray atts = msg.value(QLatin1String("attachments")).toArray();
        QCOMPARE(atts.size(), 1);
        const QJsonObject a = atts.first().toObject();
        QVERIFY(a.value(QLatin1String("voice_note")).toBool());
        QCOMPARE(a.value(QLatin1String("mime")).toString(), QStringLiteral("audio/aac"));
        // The core reads the length from the ADTS stream it got.
        const qint64 ms = a.value(QLatin1String("duration_ms")).toInteger();
        QVERIFY2(ms >= 1000 && ms <= 4000, qPrintable(QString::number(ms)));
        const QString file = a.value(QLatin1String("file")).toString();
        QVERIFY(file.startsWith(voiceDir()));
        QFile f(file);
        QVERIFY(f.open(QIODevice::ReadOnly));
        const QByteArray head = f.read(3);
        // ADTS sync word, MPEG-4, no CRC; AAC-LC, 44.1 kHz (sampling index 4).
        QCOMPARE(quint8(head[0]), quint8(0xff));
        QCOMPARE(quint8(head[1]), quint8(0xf1));
        QCOMPARE(quint8(head[2]) >> 6, 1);
        QCOMPARE((quint8(head[2]) >> 2) & 0xf, 4);
        QCOMPARE(f.permissions() & (QFileDevice::ReadGroup | QFileDevice::ReadOther), QFileDevice::Permissions());
    }

    void slideLeftCancels()
    {
        const int before = messages().size();
        const QStringList files = recordings();
        auto *mic = item("voiceButton");
        QPoint pt = centerOf(mic);
        QTest::touchEvent(window, touch).press(0, pt, window);
        QTRY_VERIFY(item("voiceDuration")->isVisible());
        QTest::qWait(600);
        for (int i = 0; i < 12; ++i) {
            pt.rx() -= 20;
            QTest::touchEvent(window, touch).move(0, pt, window);
            QTest::qWait(20);
        }
        QTRY_VERIFY(!item("voiceDuration")->isVisible());
        QTest::touchEvent(window, touch).release(0, pt, window);
        QTest::qWait(500);
        QCOMPARE(messages().size(), before);
        QCOMPARE(recordings(), files);
        QVERIFY(item("composerField")->isVisible());
    }

    void tapRecordsWithoutHolding()
    {
        const int before = messages().size();
        tap(item("voiceButton"));
        QTRY_VERIFY(item("voiceSendButton") && item("voiceSendButton")->isVisible());
        QVERIFY(item("voiceDuration")->isVisible());
        QTest::qWait(1500);
        tap(item("voiceSendButton"));
        QTRY_COMPARE(messages().size(), before + 1);
        QVERIFY(messages().last().toObject().value(QLatin1String("attachments")).toArray().first().toObject().value(QLatin1String("voice_note")).toBool());
        QTRY_VERIFY(item("voiceButton")->isVisible());
    }

    // Deleted from the bar, or too short to send: nothing is sent and no file stays behind.
    void deleteAndTooShort()
    {
        const int before = messages().size();
        const QStringList files = recordings();
        tap(item("voiceButton"));
        QTRY_VERIFY(item("voiceDeleteButton")->isVisible());
        QTest::qWait(300);
        tap(item("voiceDeleteButton"));
        QTRY_VERIFY(item("voiceButton")->isVisible());

        tap(item("voiceButton"));
        QTRY_VERIFY(item("voiceSendButton")->isVisible());
        tap(item("voiceSendButton"));
        QTRY_VERIFY(item("voiceButton")->isVisible());
        QTest::qWait(300);
        QCOMPARE(messages().size(), before);
        QCOMPARE(recordings(), files);
    }

    // On the phone the keyboard closes when recording hides the text field: the window grows and the button moves
    // away under the resting finger. That is no slide (no lock, no cancel); releasing sends.
    void holdSurvivesLayoutShift()
    {
        const int before = messages().size();
        window->resize(415, 520);
        QTest::qWait(300);
        const QPoint pt = centerOf(item("voiceButton"));
        QTest::touchEvent(window, touch).press(0, pt, window);
        QTRY_VERIFY(item("voiceDuration")->isVisible());
        window->resize(415, 920);
        QTest::qWait(300);
        QVERIFY(centerOf(item("voiceButton")).y() > pt.y() + 100);
        QTest::touchEvent(window, touch).move(0, pt + QPoint(1, 0), window);
        QTest::qWait(1200);
        QVERIFY(item("voiceDuration")->isVisible());
        QVERIFY(!item("voiceSendButton")->isVisible());
        QTest::touchEvent(window, touch).release(0, pt + QPoint(1, 0), window);
        QTRY_COMPARE(messages().size(), before + 1);
        QTRY_VERIFY(item("voiceButton")->isVisible());
    }
};

QTEST_MAIN(TestVoice)
#include "tst_voice.moc"

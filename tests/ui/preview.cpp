// SPDX-License-Identifier: AGPL-3.0-or-later
// Preview and screenshot tool for the Sigmo UI in the demo mode (DemoSession).
//
//   sigmo-ui-preview --out DIR [--sizes 415x920,920x415] [--states chatlist,chat:<thread>,menu] [--dark] [--lang de]
//   sigmo-ui-preview --unregistered --states welcome,register:phone,link --out DIR
//   sigmo-ui-preview --states unlinked,chat:Mia,menu:Mia --out DIR   (the phone unlinks the demo device first)
//   sigmo-ui-preview --states call:Mia,accept,callbar,chat:Mia,hangup --out DIR   (a call with the demo person;
//                                     videocall:Mia for video, SIGMO_CAMERA_SOURCE=test for a camera picture)
//   sigmo-ui-preview --states chat:Familie,groupcall:Familie,hangup,groupring:Wander --out DIR   (group calls: the
//                                     running call of the family joined, a member letting it ring in the hiking group;
//                                     groupvideocall:<thread> joins with the camera)
//   sigmo-ui-preview --check          load all pages offscreen, exit 1 on QML warnings
//   sigmo-ui-preview --states chatlist,chat:Mia --count --delay 1500
//                                     object counts per state; with QT_LOGGING_RULES=sigmo.perf.debug=true also the
//                                     time until each navigation step is on screen
//   sigmo-ui-preview                  interactive window with live simulation
#include "CallParticipantModel.h"
#include "CallSession.h"
#include "PerfDiagnostics.h"
#include "SigmoApi.h"
#include "SigmoModels.h"
#include "demo/DemoSession.h"
#include "platform/Settings.h"

#include <KLocalizedQmlContext>
#include <KLocalizedString>

#include <QCommandLineParser>
#include <QDir>
#include <QEventLoop>
#include <QFile>
#include <QGuiApplication>
#include <QIcon>
#include <QImage>
#include <QLinearGradient>
#include <QPainter>
#include <QQmlApplicationEngine>
#include <QQmlExtensionPlugin>
#include <QProcess>
#include <QSet>
#include <QQuickStyle>
#include <QQuickItem>
#include <QQuickWindow>
#include <QStandardPaths>
#include <QTimer>

Q_IMPORT_QML_PLUGIN(org_sigmo_uiPlugin)

namespace
{
QStringList g_warnings;
QtMessageHandler g_previous = nullptr;

// Two pictures (across and upright) and a document in the temporary folder, for the "attach" state.
QStringList sampleAttachments()
{
    const QString dir = QDir::tempPath() + QStringLiteral("/sigmo-preview-attach");
    QDir().mkpath(dir);
    QStringList out;
    const QList<QPair<QSize, QColor>> pictures{{{1600, 1000}, QColor(0x3b, 0x7d, 0xd8)}, {{900, 1400}, QColor(0xd8, 0x8a, 0x3b)}};
    int n = 0;
    for (const auto &[size, color] : pictures) {
        QImage image(size, QImage::Format_RGB32);
        QPainter p(&image);
        QLinearGradient g(0, 0, size.width(), size.height());
        g.setColorAt(0, color.lighter(140));
        g.setColorAt(1, color.darker(160));
        p.fillRect(image.rect(), g);
        p.setBrush(QColor(255, 255, 255, 200));
        p.setPen(Qt::NoPen);
        p.drawEllipse(QPoint(size.width() / 2, size.height() / 2), size.width() / 6, size.width() / 6);
        p.end();
        const QString file = dir + QStringLiteral("/photo-%1.jpg").arg(++n);
        image.save(file);
        out << file;
    }
    const QString doc = dir + QStringLiteral("/Wanderroute Brocken.pdf");
    QFile f(doc);
    if (f.open(QIODevice::WriteOnly))
        f.write("%PDF-1.4\n");
    out << doc;
    return out;
}

void messageHandler(QtMsgType type, const QMessageLogContext &ctx, const QString &msg)
{
    if (type == QtWarningMsg || type == QtCriticalMsg) {
        // Only our own QML counts; style internals may warn on offscreen.
        // Kirigami creates pushed pages before parenting them; that warning is harmless.
        if (msg.contains(QLatin1String("org/sigmo/ui")) && !msg.contains(QLatin1String("not placed in the graphics scene")))
            g_warnings << msg;
    }
    if (g_previous)
        g_previous(type, ctx, msg);
}

// Lists visible, enabled buttons that are too small to hit with a finger: icon-sized ones below minSize logical
// pixels, wide ones (labels, rows) below 3/4 of it in height. Buttons inside a larger button are skipped.
void reportSmallTargets(QQuickItem *item, const QString &state, int minSize, bool insideButton = false)
{
    if (!item || !item->isVisible() || item->opacity() <= 0.01)
        return;
    const bool button = item->inherits("QQuickAbstractButton") && item->isEnabled();
    if (button && !insideButton && item->width() > 0 && item->height() > 0) {
        const bool wide = item->width() >= 2 * minSize;
        const bool small = wide ? item->height() < minSize * 3 / 4 : (item->width() < minSize || item->height() < minSize);
        const QPointF pos = item->mapToScene(QPointF(0, 0));
        const bool onScreen = item->window() && pos.x() < item->window()->width() && pos.y() < item->window()->height()
            && pos.x() + item->width() > 0 && pos.y() + item->height() > 0;
        if (small && onScreen)
            qInfo("touch %s: %s \"%s\" %.0fx%.0f at %.0f,%.0f", qPrintable(state), item->metaObject()->className(),
                  qPrintable(item->property("text").toString()), item->width(), item->height(), pos.x(), pos.y());
    }
    for (QQuickItem *child : item->childItems())
        reportSmallTargets(child, state, minSize, insideButton || button);
}

// Counts the QObjects below root (object children and visual children, each once) and the QQuickItems among them.
void countObjects(QObject *root, QSet<QObject *> &seen, int &items)
{
    if (!root || seen.contains(root))
        return;
    seen.insert(root);
    if (auto *item = qobject_cast<QQuickItem *>(root)) {
        ++items;
        for (QQuickItem *child : item->childItems())
            countObjects(child, seen, items);
    }
    for (QObject *child : root->children())
        countObjects(child, seen, items);
}

void wait(int ms)
{
    QEventLoop loop;
    QTimer::singleShot(ms, &loop, &QEventLoop::quit);
    loop.exec();
}

// Gives the preview its own config (colors, icon theme) so the user's desktop settings do not leak in
// and nothing is written to the real config.
void prepareConfig(bool dark)
{
    const QString base = QDir::tempPath() + (dark ? QStringLiteral("/sigmo-preview-dark") : QStringLiteral("/sigmo-preview-light"));
    QDir().mkpath(base);
    const QString scheme = dark ? QStringLiteral("/usr/share/color-schemes/BreezeDark.colors") : QStringLiteral("/usr/share/color-schemes/BreezeLight.colors");
    QFile::remove(base + QStringLiteral("/kdeglobals"));
    QFile::copy(scheme, base + QStringLiteral("/kdeglobals"));
    QFile f(base + QStringLiteral("/kdeglobals"));
    if (f.open(QIODevice::Append))
        f.write(dark ? "\n[Icons]\nTheme=breeze-dark\n" : "\n[Icons]\nTheme=breeze\n");
    f.close();
    qputenv("XDG_CONFIG_HOME", base.toUtf8());
}
}

int main(int argc, char **argv)
{
    bool dark = false;
    for (int i = 1; i < argc; ++i)
        if (qstrcmp(argv[i], "--dark") == 0)
            dark = true;
    prepareConfig(dark);
    if (qEnvironmentVariableIsEmpty("QT_QUICK_CONTROLS_STYLE"))
        QQuickStyle::setStyle(QStringLiteral("org.kde.breeze"));

    QGuiApplication app(argc, argv);
    app.setOrganizationName(QStringLiteral("sigmo-preview"));
    app.setApplicationName(QStringLiteral("sigmo-ui-preview"));
    QIcon::setThemeName(dark ? QStringLiteral("breeze-dark") : QStringLiteral("breeze"));

    QCommandLineParser p;
    p.addHelpOption();
    p.addOption({QStringLiteral("out"), QStringLiteral("Directory for screenshots."), QStringLiteral("dir")});
    p.addOption({QStringLiteral("sizes"), QStringLiteral("Window sizes, e.g. 415x920,920x415."), QStringLiteral("list"),
                 QStringLiteral("415x920")});
    p.addOption({QStringLiteral("states"), QStringLiteral("UI states, name[:arg], comma separated."), QStringLiteral("list"),
                 QStringLiteral("chatlist")});
    p.addOption({QStringLiteral("prefix"), QStringLiteral("File name prefix."), QStringLiteral("text")});
    p.addOption({QStringLiteral("unregistered"), QStringLiteral("Start without account (onboarding).")});
    p.addOption({QStringLiteral("dark"), QStringLiteral("Dark color scheme.")});
    p.addOption({QStringLiteral("lang"), QStringLiteral("UI language, e.g. de."), QStringLiteral("code")});
    p.addOption({QStringLiteral("delay"), QStringLiteral("Settle time per shot in ms."), QStringLiteral("ms"), QStringLiteral("900")});
    p.addOption({QStringLiteral("check"), QStringLiteral("Load all states once and fail on QML warnings.")});
    p.addOption({QStringLiteral("phonebook"), QStringLiteral("Start with the sample phone book turned on.")});
    p.addOption({QStringLiteral("touch"), QStringLiteral("Report buttons smaller than this many logical pixels."), QStringLiteral("px")});
    p.addOption({QStringLiteral("count"), QStringLiteral("Print the number of objects in the window after each state.")});
    p.process(PerfDiagnostics::allowQmlProfiler(app.arguments()));

    if (p.isSet(QStringLiteral("lang"))) {
        const QString lang = p.value(QStringLiteral("lang"));
        qputenv("LANGUAGE", lang.toUtf8());
        QLocale::setDefault(QLocale(lang));
        KLocalizedString::setLanguages({lang});
    }
    KLocalizedString::setApplicationDomain("sigmo");
    KLocalizedString::addDomainLocaleDir("sigmo", QStringLiteral(SIGMO_PREVIEW_LOCALE_DIR));

    g_previous = qInstallMessageHandler(messageHandler);

    const bool check = p.isSet(QStringLiteral("check"));
    const bool interactive = !p.isSet(QStringLiteral("out")) && !check;
    DemoSession::Options options;
    options.registered = !p.isSet(QStringLiteral("unregistered"));
    // Screenshots and checks show the linking page with its code, not a completed link.
    options.linkDelayMs = interactive ? 8000 : 60000;
    options.simulate = interactive;
    DemoSession session(options);
    session.setUpModels();
    if (p.isSet(QStringLiteral("phonebook")) || check)
        session.settings()->setAddressBookEnabled(true);

    QQmlApplicationEngine engine;
    KLocalization::setupLocalizedContext(&engine);
    engine.loadFromModule("org.sigmo.ui", "Main");
    if (engine.rootObjects().isEmpty())
        return 1;
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
    if (!window)
        return 1;
    window->setProperty("previewHooks", true);

    // A thread id for "chat:<title>" style arguments.
    auto threadByTitle = [&session](const QString &title) {
        const QString thread = session.threadByTitle(title);
        return thread.isEmpty() ? title : thread;
    };

    if (interactive) {
        window->show();
        return app.exec();
    }

    QStringList states = p.value(QStringLiteral("states")).split(QLatin1Char(','), Qt::SkipEmptyParts);
    QStringList sizes = p.value(QStringLiteral("sizes")).split(QLatin1Char(','), Qt::SkipEmptyParts);
    if (check) {
        states = p.isSet(QStringLiteral("unregistered"))
            ? QStringList{QStringLiteral("welcome"), QStringLiteral("register:phone"), QStringLiteral("register:code"), QStringLiteral("link")}
            : QStringList{QStringLiteral("chatlist"), QStringLiteral("chat:Mia"), QStringLiteral("menu:Wander"), QStringLiteral("reactions:Mia"),
                          QStringLiteral("details:Wander"), QStringLiteral("details:Mia"), QStringLiteral("profile"), QStringLiteral("settings"),
                          QStringLiteral("newchat"), QStringLiteral("newgroup"), QStringLiteral("devices"), QStringLiteral("members:Wander"),
                          QStringLiteral("archive"), QStringLiteral("safety:Mia"), QStringLiteral("captcha"),
                          QStringLiteral("newchat:end"), QStringLiteral("dberror"), QStringLiteral("keyerror"), QStringLiteral("search:Wander"),
                          QStringLiteral("details:Lena"), QStringLiteral("person:Wander"), QStringLiteral("listsearch:a"),
                          QStringLiteral("joingroup:Emma"), QStringLiteral("joingroup:Finn"), QStringLiteral("mention:Wander"),
                          QStringLiteral("stickers:Mia"), QStringLiteral("poll:Wander"),
                          QStringLiteral("calls"), QStringLiteral("callpage"),
                          // last: the phone unlinks the device, its chats stay readable
                          QStringLiteral("unlinked"), QStringLiteral("chat:Mia"), QStringLiteral("menu:Mia"),
                          QStringLiteral("details:Wander"), QStringLiteral("relink"), QStringLiteral("relink:register")};
        sizes = {QStringLiteral("415x920"), QStringLiteral("1280x800")};
    }
    const QString outDir = p.value(QStringLiteral("out"));
    if (!outDir.isEmpty())
        QDir().mkpath(outDir);
    const int delay = p.value(QStringLiteral("delay")).toInt();
    const QString prefix = p.value(QStringLiteral("prefix"));

    // Offscreen GL surfaces keep their first size, so every further size runs in a child process.
    if (sizes.size() > 1 && !check) {
        int rc = 0;
        for (const auto &size : std::as_const(sizes)) {
            QStringList args = app.arguments().mid(1);
            const int i = args.indexOf(QStringLiteral("--sizes"));
            if (i >= 0 && i + 1 < args.size())
                args.replace(i + 1, size);
            else
                args << QStringLiteral("--sizes") << size;
            rc |= QProcess::execute(app.applicationFilePath(), args);
        }
        return rc;
    }
    int failures = 0;
    bool shown = false;
    for (const auto &size : sizes) {
        const auto wh = size.split(QLatin1Char('x'));
        if (wh.size() != 2)
            continue;
        window->resize(wh[0].toInt(), wh[1].toInt());
        if (!shown) {
            window->show();
            shown = true;
        }
        wait(300);
        for (const auto &state : states) {
            const QString name = state.section(QLatin1Char(':'), 0, 0);
            QString arg = state.section(QLatin1Char(':'), 1);
            if (!arg.isEmpty() && !arg.startsWith(QLatin1String("c:")) && !arg.startsWith(QLatin1String("g:")) && name != QLatin1String("register")
                && name != QLatin1String("newchat") && name != QLatin1String("listsearch"))
                arg = threadByTitle(arg);
            if (name == QLatin1String("captcha"))
                session.sendCaptcha();
            // Calls with the demo counterpart: "call:<thread>" / "videocall:<thread>" ring here, "accept" takes the
            // call (with the camera for a video call), "hangup" ends it; each shows the call page, "callbar" the
            // chat list during the call.
            CallSession *call = SigmoModels::api()->call();
            const auto waitForCall = [call](const QStringList &states) {
                for (int i = 0; i < 100 && !states.contains(call->state()); ++i)
                    wait(100);
                return states.contains(call->state());
            };
            if (name == QLatin1String("call") || name == QLatin1String("videocall")) {
                session.incomingCall(arg, name == QLatin1String("videocall"));
                if (!waitForCall({QStringLiteral("incoming")}))
                    qWarning("no incoming call from the demo counterpart");
            } else if (name == QLatin1String("groupcall") || name == QLatin1String("groupvideocall")) {
                // Joins the group's call or starts one (with the camera); shown once others are in it.
                call->start(arg, name == QLatin1String("groupvideocall"));
                for (int i = 0; i < 100 && (call->state() != QLatin1String("connected") || call->participants()->count() == 0); ++i)
                    wait(100);
                if (call->participants()->count() == 0)
                    qWarning("nobody in the group call");
            } else if (name == QLatin1String("groupring")) {
                session.groupCall(arg, true);
                if (!waitForCall({QStringLiteral("incoming")}))
                    qWarning("no ringing group call");
            } else if (name == QLatin1String("accept")) {
                call->accept(call->video());
                waitForCall({QStringLiteral("connected")});
            } else if (name == QLatin1String("hangup")) {
                call->hangup();
                waitForCall({QStringLiteral("ended")});
            }
            const QString hookName = name == QLatin1String("videocall") || name == QLatin1String("accept") || name == QLatin1String("hangup")
                    || name == QLatin1String("groupcall") || name == QLatin1String("groupvideocall") || name == QLatin1String("groupring")
                ? QStringLiteral("call")
                : name;
            // The phone unlinks this device; every later state shows the read-only chats.
            if (name == QLatin1String("unlinked")) {
                session.unlink();
                for (int i = 0; i < 50 && SigmoModels::api()->accountState() != QLatin1String("unlinked"); ++i)
                    wait(100);
            }
            // The start page states; every other state runs with a started core.
            if (name == QLatin1String("dberror"))
                SigmoModels::api()->setCoreState(QStringLiteral("databaseFailed"), QStringLiteral("wrong_key: file is not a database"));
            else if (name == QLatin1String("keyerror"))
                SigmoModels::api()->setCoreState(QStringLiteral("keyFailed"), i18n("The wallet did not answer."));
            else if (name == QLatin1String("starting"))
                SigmoModels::api()->setCoreState(QStringLiteral("starting"));
            else if (SigmoModels::api()->coreState() != QLatin1String("running"))
                SigmoModels::api()->setCoreState(QStringLiteral("running"));
            if (name == QLatin1String("typing")) {
                session.typing(arg);
                QMetaObject::invokeMethod(window, "preview", Q_ARG(QVariant, QStringLiteral("chat")), Q_ARG(QVariant, arg));
            } else if (name == QLatin1String("attach")) {
                // Files chosen to send in the chat arg: a picture across, one upright, a document.
                QMetaObject::invokeMethod(window, "preview", Q_ARG(QVariant, QStringLiteral("chat")), Q_ARG(QVariant, arg));
                wait(500);
                const QStringList files = sampleAttachments();
                QObject *composer = nullptr;
                for (auto *o : window->findChildren<QObject *>()) {
                    if (QByteArray(o->metaObject()->className()).startsWith("Composer_QMLTYPE") && o->property("visible").toBool())
                        composer = o;
                }
                if (!composer || !QMetaObject::invokeMethod(composer, "previewAttachments", Q_ARG(QVariant, files))) {
                    qWarning("preview state %s failed", qPrintable(state));
                    ++failures;
                }
            } else {
                QVariant ok;
                QMetaObject::invokeMethod(window, "preview", Q_RETURN_ARG(QVariant, ok), Q_ARG(QVariant, hookName), Q_ARG(QVariant, arg));
                if (!ok.toBool()) {
                    qWarning("preview state %s failed", qPrintable(state));
                    ++failures;
                }
            }
            wait(delay);
            // The overlay with popups and dialogs is a child of the content item as well.
            if (p.isSet(QStringLiteral("count"))) {
                QSet<QObject *> seen;
                int items = 0;
                countObjects(window, seen, items);
                qInfo("objects %s: %d items, %lld objects", qPrintable(state), items, static_cast<long long>(seen.size()));
            }
            if (p.isSet(QStringLiteral("touch")))
                reportSmallTargets(window->contentItem(), state, p.value(QStringLiteral("touch")).toInt());
            if (!outDir.isEmpty()) {
                QString file = state;
                file.replace(QLatin1Char(':'), QLatin1Char('-'));
                file = QStringLiteral("%1/%2%3-%4%5.png").arg(outDir, prefix, file, size, dark ? QStringLiteral("-dark") : QString());
                window->grabWindow().save(file);
                qInfo("%s", qPrintable(file));
            }
        }
    }
    if (check) {
        for (const auto &w : std::as_const(g_warnings))
            fprintf(stderr, "QML warning: %s\n", qPrintable(w));
        return g_warnings.isEmpty() && failures == 0 ? 0 : 1;
    }
    return 0;
}

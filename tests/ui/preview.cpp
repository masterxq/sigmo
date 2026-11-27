// SPDX-License-Identifier: AGPL-3.0-or-later
// Preview and screenshot tool for the Sigmo UI on top of MockCore.
//
//   sigmo-ui-preview --out DIR [--sizes 415x920,920x415] [--states chatlist,chat:<thread>,menu] [--dark] [--lang de]
//   sigmo-ui-preview --unregistered --states welcome,register:phone,link --out DIR
//   sigmo-ui-preview --check          load all pages offscreen, exit 1 on QML warnings
//   sigmo-ui-preview                  interactive window with live simulation
#include "MockCore.h"
#include "MockPhoneBook.h"
#include "MockSettings.h"
#include "SigmoApi.h"
#include "SigmoModels.h"
#include "platform/AddressBook.h"

#include <KLocalizedQmlContext>
#include <KLocalizedString>

#include <QCommandLineParser>
#include <QDir>
#include <QEventLoop>
#include <QFile>
#include <QGuiApplication>
#include <QIcon>
#include <QQmlApplicationEngine>
#include <QQmlExtensionPlugin>
#include <QProcess>
#include <QQuickStyle>
#include <QQuickItem>
#include <QQuickWindow>
#include <QStandardPaths>
#include <QTemporaryDir>
#include <QTimer>

Q_IMPORT_QML_PLUGIN(org_sigmo_uiPlugin)

namespace
{
QStringList g_warnings;
QtMessageHandler g_previous = nullptr;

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
    p.addOption({QStringLiteral("simulate"), QStringLiteral("Simulate incoming messages.")});
    p.addOption({QStringLiteral("phonebook"), QStringLiteral("Start with the sample phone book turned on.")});
    p.addOption({QStringLiteral("touch"), QStringLiteral("Report buttons smaller than this many logical pixels."), QStringLiteral("px")});
    p.process(app);

    if (p.isSet(QStringLiteral("lang"))) {
        const QString lang = p.value(QStringLiteral("lang"));
        qputenv("LANGUAGE", lang.toUtf8());
        QLocale::setDefault(QLocale(lang));
        KLocalizedString::setLanguages({lang});
    }
    KLocalizedString::setApplicationDomain("sigmo");
    KLocalizedString::addDomainLocaleDir("sigmo", QStringLiteral(SIGMO_PREVIEW_LOCALE_DIR));

    g_previous = qInstallMessageHandler(messageHandler);

    MockCore core(p.isSet(QStringLiteral("unregistered")) ? MockCore::StartState::Unregistered : MockCore::StartState::Registered);
    core.setLinkDelay(p.isSet(QStringLiteral("out")) || p.isSet(QStringLiteral("check")) ? 60000 : 8000);
    MockSettings settings;
    settings.setProperty("lastSync", QDateTime::currentMSecsSinceEpoch() - 4 * 60000);
    SigmoModels::initialize(&core, &settings);

    // Phone book: sample entries behind the real AddressBook, switched by the "addressBookEnabled" setting.
    QTemporaryDir phoneBookImages;
    AddressBook addressBook;
    addressBook.setDefaultCallingCode(QStringLiteral("+49"));
    addressBook.setSourceModel(MockPhoneBook::create(phoneBookImages.path(), &addressBook));
    if (p.isSet(QStringLiteral("phonebook")) || p.isSet(QStringLiteral("check")))
        settings.setProperty("addressBookEnabled", true);
    auto followSetting = [&] {
        addressBook.setEnabled(settings.property("addressBookEnabled").toBool());
    };
    QObject::connect(&settings, &MockSettings::changed, &addressBook, followSetting);
    followSetting();
    SigmoModels::setAddressBook(&addressBook);
    core.command({{QStringLiteral("cmd"), QStringLiteral("connect")}, {QStringLiteral("mode"), QStringLiteral("persistent")}});

    QQmlApplicationEngine engine;
    KLocalization::setupLocalizedContext(&engine);
    engine.loadFromModule("org.sigmo.ui", "Main");
    if (engine.rootObjects().isEmpty())
        return 1;
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
    if (!window)
        return 1;
    window->setProperty("previewHooks", true);

    // Find a thread id by title for "chat:<title>" style arguments.
    auto threadByTitle = [&core](const QString &title) {
        const auto threads = core.query({{QStringLiteral("q"), QStringLiteral("threads")}}).toArray();
        for (const auto &t : threads) {
            const auto o = t.toObject();
            if (o.value(QStringLiteral("title")).toString().startsWith(title, Qt::CaseInsensitive))
                return o.value(QStringLiteral("id")).toString();
        }
        return title;
    };

    const bool check = p.isSet(QStringLiteral("check"));
    if (!p.isSet(QStringLiteral("out")) && !check) {
        core.setSimulation(p.isSet(QStringLiteral("simulate")) || true);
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
                          QStringLiteral("details:Lena")};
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
                && name != QLatin1String("newchat"))
                arg = threadByTitle(arg);
            if (name == QLatin1String("captcha"))
                core.simulateSendCaptcha();
            // The start page states; every other state runs with a started core.
            if (name == QLatin1String("dberror"))
                SigmoModels::api()->setCoreState(QStringLiteral("databaseFailed"), QStringLiteral("wrong_key: file is not a database"));
            else if (name == QLatin1String("keyerror"))
                SigmoModels::api()->setCoreState(QStringLiteral("keyFailed"), QStringLiteral("The wallet did not answer."));
            else if (name == QLatin1String("starting"))
                SigmoModels::api()->setCoreState(QStringLiteral("starting"));
            else if (SigmoModels::api()->coreState() != QLatin1String("running"))
                SigmoModels::api()->setCoreState(QStringLiteral("running"));
            if (name == QLatin1String("typing")) {
                core.simulateTyping(arg);
                QMetaObject::invokeMethod(window, "preview", Q_ARG(QVariant, QStringLiteral("chat")), Q_ARG(QVariant, arg));
            } else {
                QVariant ok;
                QMetaObject::invokeMethod(window, "preview", Q_RETURN_ARG(QVariant, ok), Q_ARG(QVariant, name), Q_ARG(QVariant, arg));
                if (!ok.toBool()) {
                    qWarning("preview state %s failed", qPrintable(state));
                    ++failures;
                }
            }
            wait(delay);
            // The overlay with popups and dialogs is a child of the content item as well.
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

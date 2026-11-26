// SPDX-License-Identifier: AGPL-3.0-or-later
#include "Application.h"
#include "Services.h"
#include "UiSettings.h"
#include "CoreBoot.h"
#include "platform/AddressBook.h"
#include "platform/Settings.h"
#include "mock/MockCore.h"
#include "models/SigmoApi.h"
#include "models/SigmoModels.h"
#ifdef SIGMO_WITH_RUST_CORE
#include "bridge/RustCore.h"
#endif

#include <KAboutData>
#include <KDBusService>
#include <KLocalizedQmlContext>
#include <KLocalizedString>
#include <KSignalHandler>
#include <QApplication>
#include <QCommandLineParser>
#include <QDateTime>
#include <QDir>
#include <QIcon>
#include <QLoggingCategory>
#include <QQmlApplicationEngine>
#include <QQmlExtensionPlugin>
#include <QStandardPaths>
#include <QTimer>
#include <QUrl>

#include <csignal>
#include <functional>
#include <memory>

Q_IMPORT_QML_PLUGIN(org_sigmo_uiPlugin)

Q_LOGGING_CATEGORY(lcMain, "sigmo.main")

using namespace Qt::StringLiterals;

namespace
{
struct Options {
    bool background = false;
    QStringList urls;
};

// Requests from outside (launcher, links) that arrive while the core is still starting wait until the attempt is
// over: before that the account state is unknown (the window would show the welcome page, commands would go
// nowhere, a captcha link could land in the wrong place).
class StartGate
{
public:
    void run(std::function<void()> action)
    {
        if (m_open) {
            action();
        } else {
            m_waiting.append(std::move(action));
        }
    }
    void setOpen(bool open)
    {
        m_open = open;
        while (m_open && !m_waiting.isEmpty()) {
            m_waiting.takeFirst()();
        }
    }

private:
    bool m_open = false;
    QList<std::function<void()>> m_waiting;
};

Options parse(QCommandLineParser &parser, const QStringList &arguments)
{
    parser.parse(arguments);
    Options o;
    o.background = parser.isSet(u"background"_s);
    o.urls = parser.positionalArguments();
    return o;
}

// sgnl:// and signalcaptcha:// links from the browser or other apps.
void handleUrls(const QStringList &urls, SigmoApi *api, Application *app)
{
    for (const QString &url : urls) {
        const QString scheme = QUrl(url).scheme();
        if (scheme == u"signalcaptcha") {
            api->handleCaptchaUrl(url);
            app->showWindow();
        } else if (scheme == u"sgnl") {
            // Group invite links and contact links: shown in the window; the UI decides what to do with them.
            app->showWindow();
            // Only where the link points: the rest carries phone numbers or group keys and invite passwords.
            qCInfo(lcMain) << "signal link received for" << QUrl(url).host();
        }
    }
}
}

int main(int argc, char *argv[])
{
    // KStatusNotifierItem builds a QMenu, so this has to be a widgets application.
    QApplication qapp(argc, argv);
    QApplication::setQuitOnLastWindowClosed(false);
    KLocalizedString::setApplicationDomain("sigmo");

    KAboutData about(u"sigmo"_s,
                     i18n("Sigmo"),
                     QStringLiteral(SIGMO_VERSION),
                     i18n("Messenger for Signal"),
                     KAboutLicense::Custom,
                     i18n("Unofficial client, not affiliated with Signal Messenger LLC."));
    // KAboutLicense has no AGPL key. presage is AGPL-3.0-only, so the program as a whole is too.
    about.setLicenseText(i18n("GNU Affero General Public License, version 3\nhttps://www.gnu.org/licenses/agpl-3.0.html"));
    about.setOrganizationDomain("sigmo.org");
    about.setDesktopFileName(u"org.sigmo.Sigmo"_s);
    KAboutData::setApplicationData(about);
    // KDBusService builds its bus name from the reversed organization domain and the application name. D-Bus
    // activation (DBusActivatable in the desktop file) expects the desktop file id, org.sigmo.Sigmo, and bus
    // names are case sensitive. Paths that would follow the application name are set explicitly below.
    QCoreApplication::setApplicationName(u"Sigmo"_s);
    QApplication::setWindowIcon(QIcon::fromTheme(u"org.sigmo.Sigmo"_s));

    QCommandLineParser parser;
    about.setupCommandLine(&parser);
    parser.addOption({u"background"_s, i18n("Start without a window and keep running in the background.")});
    parser.addOption({u"mock"_s, i18n("Use built-in sample data instead of a Signal account (for development).")});
    parser.addOption({u"no-keychain"_s, i18n("Keep the database key in a file instead of the wallet.")});
    parser.addOption({u"data-dir"_s, i18n("Directory for account data and databases."), u"dir"_s});
    parser.addPositionalArgument(u"urls"_s, i18n("sgnl:// or signalcaptcha:// links to open."), u"[urls...]"_s);
    parser.process(qapp);
    about.processCommandLine(&parser);

    // One instance per session; a second start forwards its arguments here.
    KDBusService dbusService(KDBusService::Unique);

    const Options options = parse(parser, QCoreApplication::arguments());

    // Backend.
    CoreBackend *core = nullptr;
#ifdef SIGMO_WITH_RUST_CORE
    RustCore *rustCore = nullptr;
    if (!parser.isSet(u"mock"_s)) {
        rustCore = new RustCore(&qapp);
        core = rustCore;
    }
#endif
    if (!core) {
        core = new MockCore(MockCore::StartState::Registered, &qapp);
    }

    // Window life cycle and platform services.
    Application *app = nullptr;
    Application::Ui ui;
    ui.module = u"org.sigmo.ui"_s;
    ui.component = u"Main"_s;
    ui.prepare = [](QQmlApplicationEngine &engine) {
        KLocalization::setupLocalizedContext(&engine);
        SigmoModels::registerImageProviders(&engine);
    };
    app = new Application(ui, &qapp);
    auto *services = new Services(core, app, &qapp);
    auto *settings = new UiSettings(services, &qapp);
    SigmoApi *api = SigmoModels::initialize(core, settings);
    // UI state of the QML pages (Settings in Main.qml); fixed, as the default file would follow the application name.
    api->setUiSettingsLocation(QUrl::fromLocalFile(
        QStandardPaths::writableLocation(QStandardPaths::GenericConfigLocation) + u"/sigmo.org/sigmo.conf"_s));
    SigmoModels::setAddressBook(services->addressBook());

    // UI state that the platform needs: the chat on screen gets no notifications.
    auto updateActiveThread = [api, services] {
        services->setActiveThread(api->windowActive() ? api->activeThread() : QString());
    };
    QObject::connect(api, &SigmoApi::activeThreadChanged, &qapp, updateActiveThread);
    QObject::connect(api, &SigmoApi::windowActiveChanged, &qapp, updateActiveThread);
    QObject::connect(api, &SigmoApi::openThreadRequested, app, &Application::openThread);
    // "Reply" from a notification: Services already opened the window on the thread; focus the input there.
    QObject::connect(services, &Services::replyRequested, api, &SigmoApi::focusComposer, Qt::QueuedConnection);
    QObject::connect(app, &Application::windowVisibleChanged, &qapp, [api, services](bool visible) {
        if (!visible) {
            api->setWindowActive(false);
            if (!services->settings()->runInBackground()) {
                QCoreApplication::quit();
            }
        }
    });

    // Further starts of the program (launcher, links, D-Bus activation).
    auto gate = std::make_shared<StartGate>();
    QObject::connect(&dbusService, &KDBusService::activateRequested, &qapp,
                     [&parser, api, app, gate](const QStringList &arguments, const QString &) {
                         const Options o = parse(parser, arguments);
                         gate->run([o, api, app] {
                             if (!o.urls.isEmpty()) {
                                 handleUrls(o.urls, api, app);
                             } else if (!o.background) {
                                 app->showWindow();
                             }
                         });
                     });
    // The desktop file declares no actions; any action request brings up the window.
    QObject::connect(&dbusService, &KDBusService::activateActionRequested, &qapp,
                     [app, gate](const QString &action, const QVariant &) {
                         qCDebug(lcMain) << "action requested:" << action;
                         gate->run([app] {
                             app->showWindow();
                         });
                     });
    QObject::connect(&dbusService, &KDBusService::openRequested, &qapp, [api, app, gate](const QList<QUrl> &urls) {
        qCDebug(lcMain) << "open requested with" << urls.size() << "link(s)";
        QStringList list;
        for (const QUrl &url : urls) {
            list << url.toString();
        }
        gate->run([list, api, app] {
            handleUrls(list, api, app);
        });
    });

    // Services, then the window or links of this start; then requests that came in meanwhile.
    auto startUi = [&options, services, api, app, gate] {
        services->start();
        if (!options.urls.isEmpty()) {
            handleUrls(options.urls, api, app);
        } else if (!options.background) {
            app->showWindow();
        }
        gate->setOpen(true);
    };

#ifdef SIGMO_WITH_RUST_CORE
    if (rustCore) {
        QString dataDir = parser.value(u"data-dir"_s);
        if (dataDir.isEmpty()) {
            // Not AppDataLocation: that follows the application name.
            dataDir = QStandardPaths::writableLocation(QStandardPaths::GenericDataLocation) + u"/sigmo"_s;
        }
        const bool useKeychain = !parser.isSet(u"no-keychain"_s);

        auto *boot = new CoreBoot(dataDir,
                                  useKeychain,
                                  {[rustCore](const QString &dir, const QString &key) {
                                       return rustCore->start(dir, key);
                                   },
                                   [rustCore] {
                                       rustCore->shutdown();
                                       return true;
                                   }},
                                  &qapp);
        // Errors are queued so that a window opened by the first attempt is loaded before the dialog is asked for.
        // Without a window (start in the background) the tray and a notification tell that nothing is received.
        QObject::connect(boot, &CoreBoot::keyFailed, api, [api, services](const QString &message) {
            Q_EMIT api->errorOccurred(u"keychain"_s, message);
            services->reportProblem(i18n("The wallet did not hand out the key for your messages."));
        }, Qt::QueuedConnection);
        QObject::connect(boot, &CoreBoot::databaseFailed, api, [api, services](const QString &message) {
            Q_EMIT api->errorOccurred(u"database"_s, message);
            services->reportProblem(i18n("Your messages cannot be opened."));
        }, Qt::QueuedConnection);
        QObject::connect(boot, &CoreBoot::coreStarted, services, &Services::clearProblem);
        // Account state right away, not only once the core's first event arrives: requests waiting at the gate
        // (a captcha link for example) depend on it.
        QObject::connect(boot, &CoreBoot::coreStarted, api, &SigmoApi::refresh);
        // Services and window come up after the first attempt, whatever its result. Later attempts (trying the
        // key again, starting over) close the gate while they run.
        QObject::connect(boot, &CoreBoot::attemptFinished, &qapp, [startUi, gate, started = false]() mutable {
            if (!std::exchange(started, true)) {
                startUi();
            } else {
                gate->setOpen(true);
            }
        });
        QObject::connect(boot, &CoreBoot::attemptStarted, &qapp, [gate] {
            gate->setOpen(false);
        });
        // "Try again" after a wallet error; "Start over" after a database that does not open (old data kept aside).
        QObject::connect(api, &SigmoApi::keyRetryRequested, boot, &CoreBoot::retryKey);
        QObject::connect(api, &SigmoApi::dataResetRequested, boot, &CoreBoot::resetData);
        boot->start();
    } else
#endif
    {
        startUi();
    }

    // Logout and shutdown end the session with SIGTERM (systemd), a terminal with SIGINT or SIGHUP: leave the event
    // loop so that the core is stopped properly below.
    for (const int signal : {SIGTERM, SIGINT, SIGHUP}) {
        KSignalHandler::self()->watchSignal(signal);
    }
    QObject::connect(KSignalHandler::self(), &KSignalHandler::signalReceived, &qapp, [](int signal) {
        qCInfo(lcMain) << "quitting on signal" << signal;
        QCoreApplication::quit();
    });

    const int rc = QApplication::exec();
    core->shutdown();
    qCInfo(lcMain) << "core stopped, exiting";
    return rc;
}

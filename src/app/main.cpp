// SPDX-License-Identifier: AGPL-3.0-or-later
#include "Application.h"
#include "Services.h"
#include "UiSettings.h"
#include "DataReset.h"
#include "platform/AddressBook.h"
#include "platform/Settings.h"
#include "bridge/DatabaseKey.h"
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

Q_IMPORT_QML_PLUGIN(org_sigmo_uiPlugin)

Q_LOGGING_CATEGORY(lcMain, "sigmo.main")

using namespace Qt::StringLiterals;

namespace
{
struct Options {
    bool background = false;
    QStringList urls;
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
            qCInfo(lcMain) << "signal link received:" << url;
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
    QObject::connect(&dbusService, &KDBusService::activateRequested, &qapp,
                     [&parser, api, app](const QStringList &arguments, const QString &) {
                         const Options o = parse(parser, arguments);
                         if (!o.urls.isEmpty()) {
                             handleUrls(o.urls, api, app);
                         } else if (!o.background) {
                             app->showWindow();
                         }
                     });
    // The desktop file declares no actions; any action request brings up the window.
    QObject::connect(&dbusService, &KDBusService::activateActionRequested, &qapp,
                     [app](const QString &action, const QVariant &) {
                         qCDebug(lcMain) << "action requested:" << action;
                         app->showWindow();
                     });
    QObject::connect(&dbusService, &KDBusService::openRequested, &qapp, [api, app](const QList<QUrl> &urls) {
        qCDebug(lcMain) << "open requested with" << urls.size() << "link(s)";
        QStringList list;
        for (const QUrl &url : urls) {
            list << url.toString();
        }
        handleUrls(list, api, app);
    });

    auto startUi = [&options, services, api, app] {
        services->start();
        if (!options.urls.isEmpty()) {
            handleUrls(options.urls, api, app);
        } else if (!options.background) {
            app->showWindow();
        }
    };

#ifdef SIGMO_WITH_RUST_CORE
    if (rustCore) {
        QString dataDir = parser.value(u"data-dir"_s);
        if (dataDir.isEmpty()) {
            // Not AppDataLocation: that follows the application name.
            dataDir = QStandardPaths::writableLocation(QStandardPaths::GenericDataLocation) + u"/sigmo"_s;
        }
        const bool useKeychain = !parser.isSet(u"no-keychain"_s);

        // Errors are reported after the window had a chance to load, otherwise nobody would see them.
        auto reportError = [api](const QString &message) {
            QTimer::singleShot(0, api, [api, message] {
                Q_EMIT api->errorOccurred(u"database"_s, message);
            });
        };

        // Fetches the key and starts the core; firstStart also brings up services and window.
        auto bootCore = std::make_shared<std::function<void(bool)>>();
        *bootCore = [rustCore, dataDir, useKeychain, startUi, reportError, &qapp](bool firstStart) {
            QDir().mkpath(dataDir);
            auto *key = new DatabaseKey(dataDir, &qapp);
            key->setUseKeychain(useKeychain);
            QObject::connect(key, &DatabaseKey::ready, &qapp, [=](const QString &k) {
                key->deleteLater();
                const QString error = rustCore->start(dataDir, k);
                if (firstStart) {
                    startUi();
                }
                if (!error.isEmpty()) {
                    reportError(i18n("The message database could not be opened: %1", error));
                }
            });
            QObject::connect(key, &DatabaseKey::failed, &qapp, [=](const QString &message) {
                key->deleteLater();
                qCWarning(lcMain) << "database key unavailable:" << message;
                if (firstStart) {
                    startUi();
                }
                reportError(i18n("The key for the message database could not be read from the wallet: %1", message));
            });
            key->load();
        };

        // "Start over" after a broken database: the old data is kept next to the new directory, never deleted.
        auto *reset = new DataReset([rustCore, dataDir, bootCore] {
            rustCore->shutdown();
            const QString backup =
                dataDir + u".backup-"_s + QDateTime::currentDateTime().toString(u"yyyyMMdd-HHmmss"_s);
            if (QDir(dataDir).exists() && !QDir().rename(dataDir, backup)) {
                qCWarning(lcMain) << "could not move" << dataDir << "aside";
            } else {
                qCInfo(lcMain) << "data reset, old data kept in" << backup;
            }
            (*bootCore)(false);
        }, &qapp);
        QObject::connect(api, &SigmoApi::dataResetRequested, reset, &DataReset::run);

        (*bootCore)(true);
    } else
#endif
    {
        startUi();
    }

    const int rc = QApplication::exec();
    core->shutdown();
    return rc;
}

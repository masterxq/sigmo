// SPDX-License-Identifier: AGPL-3.0-or-later
#include "Services.h"

#include "Application.h"
#include "bridge/CoreBackend.h"
#include "log/Log.h"
#include "log/LogCategories.h"
#include "models/CallSession.h"
#include "models/SigmoApi.h"
#include "platform/AddressBook.h"
#include "platform/CallInhibitor.h"
#ifdef LINAUTO
#include "platform/CarDisplay.h"
#endif
#include "platform/ClockJumpDetector.h"
#include "platform/ContactDirectory.h"
#include "platform/NetworkMonitor.h"
#include "platform/Notifier.h"
#include "platform/PowerState.h"
#include "platform/Settings.h"
#ifdef TUXLING
#include "platform/LullRuns.h"
#endif
#include "platform/SleepMonitor.h"
#include "platform/TrayIndicator.h"
#include "platform/WakeupScheduler.h"
#include "sync/SyncScheduler.h"

#include <KLocalizedString>
#include <KWindowSystem>
#include <QCoreApplication>
#include <QMetaEnum>

using namespace Qt::StringLiterals;

namespace
{
void useToken(const QString &token)
{
    if (!token.isEmpty()) {
        KWindowSystem::setCurrentXdgActivationToken(token);
    }
}

qint64 msOf(const QDateTime &t)
{
    return t.isValid() ? t.toMSecsSinceEpoch() : 0;
}
}

Services::Services(CoreBackend *core, Application *app, Settings *settings, QObject *parent)
    : QObject(parent)
    , m_core(core)
    , m_app(app)
    , m_settings(settings)
    , m_network(new NetworkMonitor(this))
    , m_sleep(new SleepMonitor(this))
    , m_wakeup(new WakeupScheduler(this))
    , m_jump(new ClockJumpDetector(nullptr, this))
    , m_power(new PowerState(this))
    , m_scheduler(new SyncScheduler(core, m_sleep, m_wakeup, nullptr, Backoff(), this))
    , m_addressBook(new AddressBook(this))
    , m_contacts(new ContactDirectory(core, m_addressBook, this))
    , m_notifier(new Notifier(core, this))
    , m_tray(new TrayIndicator(core, this))
    , m_callInhibitor(new CallInhibitor(m_sleep, this))
{
    // Scheduler inputs.
#ifdef TUXLING
    m_scheduler->setRunControl(new LullRuns(this));
#endif
    connect(m_network, &NetworkMonitor::networkChanged, m_scheduler, &SyncScheduler::setNetwork);
    connect(m_network, &NetworkMonitor::changed, m_scheduler, &SyncScheduler::networkChanged);
    connect(m_network, &NetworkMonitor::mediumChanged, m_scheduler, &SyncScheduler::mediumChanged);
    connect(m_network, &NetworkMonitor::meteredChanged, this, &Services::sendNetworkState);
    connect(m_sleep, &SleepMonitor::aboutToSleep, m_scheduler, &SyncScheduler::prepareForSleep);
    connect(m_sleep, &SleepMonitor::resumed, m_scheduler, &SyncScheduler::resumed);
    connect(m_sleep, &SleepMonitor::resumed, m_jump, &ClockJumpDetector::rebase);
    connect(m_sleep, &SleepMonitor::resumed, m_network, &NetworkMonitor::recheck);
    connect(m_jump, &ClockJumpDetector::sleepDetected, m_scheduler, &SyncScheduler::resumed);
    connect(m_sleep, &SleepMonitor::availableChanged, m_jump, [this](bool available) {
        m_jump->setPolling(!available);
    });
    m_jump->setPolling(!m_sleep->isAvailable());
    connect(m_power, &PowerState::levelChanged, m_scheduler, &SyncScheduler::setPower);
    connect(m_app, &Application::windowVisibleChanged, m_scheduler, &SyncScheduler::setWindowVisible);

    // Settings.
    for (auto signal : {&Settings::syncModeChanged, &Settings::wakeIntervalChanged, &Settings::nightStretchChanged,
                        &Settings::nightHoursChanged, &Settings::lowBatteryStretchChanged,
                        &Settings::notificationPreviewChanged, &Settings::inlineReplyChanged,
                        &Settings::notificationsEnabledChanged, &Settings::windowReleaseDelayChanged,
                        &Settings::logLevelChanged, &Settings::logToFileChanged}) {
        connect(m_settings, signal, this, &Services::applySettings);
    }
    connect(m_settings, &Settings::autoDownloadOnMeteredChanged, this, &Services::sendNetworkState);

    m_contacts->followSettings(m_settings);

    // Notifications and tray open the window.
    m_notifier->setContacts(m_contacts);
#ifdef LINAUTO
    // The chats for a car display; the car user interface calls only while a car is connected.
    if (!(new CarDisplay(core, m_contacts, this))->start()) {
        qCWarning(lcApp) << "car display: the bus name is taken";
    }
#endif
    connect(m_notifier, &Notifier::openThread, this, [this](const QString &thread, const QString &token) {
        useToken(token);
        m_app->openThread(thread);
    });
    connect(m_notifier, &Notifier::problemActivated, this, [this](const QString &token) {
        useToken(token);
        m_app->showWindow();
    });
    connect(m_tray, &TrayIndicator::activateRequested, this, [this](const QString &token) {
        useToken(token);
        m_app->showWindow();
    });
    connect(m_tray, &TrayIndicator::openThreadRequested, this, [this](const QString &thread, const QString &token) {
        useToken(token);
        m_app->openThread(thread);
    });
    connect(m_app, &Application::windowVisibleChanged, this, [this](bool visible) {
        if (visible) {
            return;
        }
        m_notifier->setActiveThread({});
        if (m_api) {
            m_api->setWindowActive(false);
        }
        if (!m_settings->runInBackground()) {
            qCInfo(lcMain) << "window closed, not running in the background: quitting";
            QCoreApplication::quit();
        }
    });

    connect(m_scheduler, &SyncScheduler::stateChanged, this, &Services::publishSyncStatus);
    connect(m_scheduler, &SyncScheduler::statusChanged, this, &Services::publishSyncStatus);
    connect(m_scheduler, &SyncScheduler::lastSyncChanged, this, &Services::publishSyncStatus);
    connect(m_scheduler, &SyncScheduler::nextSyncChanged, this, &Services::publishSyncStatus);

    connect(m_core, &CoreBackend::event, this, &Services::onCoreEvent);
    applySettings();
}

void Services::attachApi(SigmoApi *api)
{
    m_api = api;
    // The chat on screen gets no notifications.
    const auto updateActiveThread = [this] {
        const QString thread = m_api->windowActive() ? m_api->activeThread() : QString();
        m_notifier->setActiveThread(thread);
    };
    connect(api, &SigmoApi::activeThreadChanged, this, updateActiveThread);
    connect(api, &SigmoApi::windowActiveChanged, this, updateActiveThread);
    connect(api, &SigmoApi::openThreadRequested, m_app, &Application::openThread);
    connect(api, &SigmoApi::fetchRequested, m_scheduler, &SyncScheduler::fetchNow);
    // "Reply" from a notification: open the window on the thread, then focus the input there.
    connect(m_notifier, &Notifier::replyRequested, this, [this](const QString &thread, const QString &token) {
        useToken(token);
        m_app->openThread(thread);
        QMetaObject::invokeMethod(m_api, [this, thread] { m_api->focusComposer(thread); }, Qt::QueuedConnection);
    });

    CallSession *call = api->call();
    const auto followCall = [this, call] {
        m_callInhibitor->setKeepAwake(call->keepAwake());
        m_callInhibitor->setKeepScreenOn(call->keepScreenOn());
    };
    connect(call, &CallSession::changed, this, followCall);
    followCall();
    connect(m_notifier, &Notifier::acceptCallRequested, this, [this, call](const QString &callId, bool video, const QString &token) {
        if (call->callId() != callId) {
            return;
        }
        useToken(token);
        m_app->showWindow();
        call->accept(video);
    });
    connect(m_notifier, &Notifier::declineCallRequested, call, [call](const QString &callId) {
        if (call->callId() == callId) {
            call->decline();
        }
    });
    connect(m_notifier, &Notifier::openCallRequested, this, [this, call](const QString &token) {
        useToken(token);
        m_app->showWindow();
        Q_EMIT call->showRequested();
    });
    connect(m_notifier, &Notifier::callBackRequested, this, [this, call](const QString &thread, bool video, const QString &token) {
        useToken(token);
        m_app->showWindow();
        call->callBack(thread, video);
    });
    publishSyncStatus();
}

void Services::start()
{
    m_scheduler->setNetwork(m_network->network());
    m_scheduler->setPower(m_power->level());
    const QJsonObject account = m_core->query({{u"q"_s, u"account"_s}}).toObject();
    m_scheduler->setAccountReady(account.value(u"state").toString() == u"registered");
    applySettings();
    sendNetworkState();
    m_scheduler->start();
}

void Services::reportProblem(const QString &text)
{
    m_tray->setProblem(text);
    if (!m_app->windowVisible()) {
        m_notifier->showProblem(i18nc("@title notification", "Sigmo cannot receive messages"), i18n("%1 Tap to open Sigmo.", text));
    }
}

void Services::clearProblem()
{
    m_captchaProblem = false;
    m_tray->setProblem({});
    m_notifier->clearProblem();
}

void Services::applySettings()
{
    Log::setLevel(m_settings->logLevel());
    Log::setFileEnabled(m_settings->logToFile());

    m_scheduler->setMode(m_settings->syncMode());
    m_scheduler->setWakeIntervalMinutes(m_settings->wakeInterval());
    m_scheduler->setNightStretch(m_settings->nightStretch());
    m_scheduler->setNightHours(m_settings->nightStartHour(), m_settings->nightEndHour());
    m_scheduler->setLowBatteryStretch(m_settings->lowBatteryStretch());

    m_notifier->setEnabled(m_settings->notificationsEnabled());
    m_notifier->setPreview(m_settings->notificationPreview());
    m_notifier->setInlineReply(m_settings->inlineReply());


    m_app->setEngineGracePeriod(std::chrono::seconds(m_settings->windowReleaseDelay()));
}

void Services::sendNetworkState()
{
    // The core keeps automatic downloads small on metered networks unless the user allows them there.
    const bool metered = m_network->isMetered() && !m_settings->autoDownloadOnMetered();
    m_core->command(QJsonObject{{u"cmd"_s, u"network"_s}, {u"metered"_s, metered}});
}

void Services::publishSyncStatus()
{
    if (!m_api) {
        return;
    }
    const QString state = QString::fromLatin1(QMetaEnum::fromType<SyncScheduler::State>().valueToKey(int(m_scheduler->state()))).toLower();
    m_api->setSyncStatus(state, m_scheduler->syncing(), msOf(m_scheduler->lastSync()), msOf(m_scheduler->nextSync()),
                         msOf(m_scheduler->retryAt()));
}

void Services::onCoreEvent(const QString &type, const QJsonObject &payload)
{
    const bool hidden = !m_app->windowVisible();
    if (type == "captcha_required"_L1 && payload.value(u"scope").toString() == "send"_L1) {
        // Messages wait until the user solves the check; without a window nobody would notice.
        if (hidden) {
            m_captchaProblem = true;
            m_notifier->showProblem(i18nc("@title notification", "Messages are waiting"),
                                    i18n("Signal asks you to confirm that you are not a robot. Tap to open Sigmo."));
        }
    } else if (type == "result"_L1 && m_captchaProblem && payload.value(u"cmd").toString() == "submit_captcha"_L1
               && payload.value(u"ok").toBool()) {
        m_captchaProblem = false;
        m_notifier->clearProblem();
    } else if (type == "error"_L1) {
        const QString scope = payload.value(u"scope").toString();
        if (scope == "account"_L1) {
            reportProblem(i18n("Your account could not be loaded."));
        } else if (scope == "send"_L1 && hidden) {
            m_notifier->showFailure(i18nc("@title notification", "Message not sent"), i18n("Open Sigmo to see which message failed."));
        }
    } else if (type == "account_state"_L1) {
        // Comes after every start of the core (also a later one, after a key or start error) and after linking.
        sendNetworkState();
        const QString state = payload.value(u"state").toString();
        const bool unlinked = state == "unlinked"_L1;
        if (unlinked && !m_unlinkedProblem) {
            m_unlinkedProblem = true;
            reportProblem(i18n("This device is no longer linked to your Signal account."));
        } else if (!unlinked && m_unlinkedProblem) {
            m_unlinkedProblem = false;
            clearProblem();
        } else if (m_captchaProblem && state == "unregistered"_L1) {
            // Signed out: the waiting messages are gone.
            clearProblem();
        }
    }
}

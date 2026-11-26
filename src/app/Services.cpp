// SPDX-License-Identifier: AGPL-3.0-or-later
#include "Services.h"

#include "Application.h"
#include "bridge/CoreBackend.h"
#include "platform/AddressBook.h"
#include "platform/ClockJumpDetector.h"
#include "platform/NetworkMonitor.h"
#include "platform/Notifier.h"
#include "platform/PhoneNumbers.h"
#include "platform/PowerState.h"
#include "platform/Settings.h"
#include "platform/SleepMonitor.h"
#include "platform/TrayIndicator.h"
#include "platform/WakeupScheduler.h"
#include "sync/SyncScheduler.h"

#include <KLocalizedString>
#include <KWindowSystem>
#include <QJsonObject>

namespace
{
void useToken(const QString &token)
{
    if (!token.isEmpty()) {
        KWindowSystem::setCurrentXdgActivationToken(token);
    }
}
}

Services::Services(CoreBackend *core, Application *app, QObject *parent)
    : QObject(parent)
    , m_core(core)
    , m_app(app)
    , m_settings(new Settings(this))
    , m_network(new NetworkMonitor(this))
    , m_sleep(new SleepMonitor(this))
    , m_wakeup(new WakeupScheduler(this))
    , m_jump(new ClockJumpDetector(nullptr, this))
    , m_power(new PowerState(this))
    , m_scheduler(new SyncScheduler(core, m_sleep, m_wakeup, nullptr, Backoff(), this))
    , m_notifier(new Notifier(core, this))
    , m_tray(new TrayIndicator(core, this))
    , m_addressBook(new AddressBook(this))
{
    // Scheduler inputs.
    connect(m_network, &NetworkMonitor::networkChanged, m_scheduler, &SyncScheduler::setNetwork);
    connect(m_network, &NetworkMonitor::changed, m_scheduler, &SyncScheduler::networkChanged);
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
                        &Settings::addressBookEnabledChanged, &Settings::defaultCallingCodeChanged,
                        &Settings::windowReleaseDelayChanged}) {
        connect(m_settings, signal, this, &Services::applySettings);
    }

    // Notifications and tray open the window.
    connect(m_notifier, &Notifier::openThread, this, [this](const QString &thread, const QString &token) {
        useToken(token);
        m_app->openThread(thread);
    });
    connect(m_notifier, &Notifier::replyRequested, this, [this](const QString &thread, const QString &token) {
        useToken(token);
        m_app->openThread(thread);
        Q_EMIT replyRequested(thread);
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
        if (!visible) {
            m_notifier->setActiveThread({});
        }
    });

    m_notifier->setAddressBook(m_addressBook);

    connect(m_core, &CoreBackend::event, this, &Services::onCoreEvent);
    applySettings();
}

void Services::start()
{
    m_scheduler->setNetwork(m_network->network());
    m_scheduler->setPower(m_power->level());
    const QJsonObject account = m_core->query({{QStringLiteral("q"), QStringLiteral("account")}}).toObject();
    m_ownNumber = account.value(u"number").toString();
    m_scheduler->setAccountReady(account.value(u"state").toString() == u"registered");
    applySettings();
    m_scheduler->start();
}

void Services::reportProblem(const QString &text)
{
    m_tray->setProblem(text);
    if (!m_app->windowVisible()) {
        m_notifier->showProblem(i18nc("@title notification", "Sigmo cannot receive messages"),
                                i18n("%1 Tap to open Sigmo.", text));
    }
}

void Services::clearProblem()
{
    m_tray->setProblem({});
    m_notifier->clearProblem();
}

void Services::setActiveThread(const QString &thread)
{
    m_notifier->setActiveThread(thread);
    if (!thread.isEmpty()) {
        m_notifier->clearThread(thread);
    }
}

void Services::applySettings()
{
    m_scheduler->setMode(m_settings->syncMode());
    m_scheduler->setWakeIntervalMinutes(m_settings->wakeInterval());
    m_scheduler->setNightStretch(m_settings->nightStretch());
    m_scheduler->setNightHours(m_settings->nightStartHour(), m_settings->nightEndHour());
    m_scheduler->setLowBatteryStretch(m_settings->lowBatteryStretch());

    m_notifier->setPreview(m_settings->notificationPreview());
    m_notifier->setInlineReply(m_settings->inlineReply());

    m_addressBook->setEnabled(m_settings->addressBookEnabled());
    const QString code = m_settings->defaultCallingCode();
    m_addressBook->setDefaultCallingCode(code.isEmpty() ? PhoneNumbers::callingCode(m_ownNumber) : code);

    m_app->setEngineGracePeriod(std::chrono::seconds(m_settings->windowReleaseDelay()));
}

void Services::onCoreEvent(const QString &type, const QJsonObject &payload)
{
    if (type == u"account_state") {
        const QString number = payload.value(u"number").toString();
        if (!number.isEmpty() && number != m_ownNumber) {
            m_ownNumber = number;
            applySettings();
        }
    }
}

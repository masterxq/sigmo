// SPDX-License-Identifier: AGPL-3.0-or-later
#include "UiSettings.h"

#include "Services.h"
#include "platform/AddressBook.h"
#include "platform/Notifier.h"
#include "platform/Settings.h"
#include "sync/SyncScheduler.h"

#include <KConfigGroup>
#include <KSharedConfig>

using namespace Qt::StringLiterals;

namespace
{
KConfigGroup notificationGroup()
{
    return KSharedConfig::openConfig(u"sigmorc"_s)->group(u"Notifications"_s);
}
}

UiSettings::UiSettings(Services *services, QObject *parent)
    : QObject(parent)
    , m_services(services)
{
    m_notificationsEnabled = notificationGroup().readEntry("Enabled", true);
    m_services->notifier()->setEnabled(m_notificationsEnabled);

    Settings *s = m_services->settings();
    for (auto signal : {&Settings::syncModeChanged, &Settings::wakeIntervalChanged, &Settings::runInBackgroundChanged,
                        &Settings::addressBookEnabledChanged, &Settings::notificationPreviewChanged,
                        &Settings::inlineReplyChanged, &Settings::autoCollapseWindowChanged}) {
        connect(s, signal, this, &UiSettings::changed);
    }
    connect(m_services->scheduler(), &SyncScheduler::lastSyncChanged, this, &UiSettings::changed);
    connect(m_services->scheduler(), &SyncScheduler::nextSyncChanged, this, &UiSettings::changed);
}

QString UiSettings::syncMode() const
{
    return m_services->settings()->syncMode() == Sync::Mode::Sparse ? u"economical"_s : u"persistent"_s;
}

void UiSettings::setSyncMode(const QString &mode)
{
    m_services->settings()->setSyncMode(mode == u"economical" ? Sync::Mode::Sparse : Sync::Mode::Persistent);
}

int UiSettings::wakeupInterval() const
{
    return m_services->settings()->wakeInterval();
}

void UiSettings::setWakeupInterval(int minutes)
{
    m_services->settings()->setWakeInterval(minutes);
}

bool UiSettings::runInBackground() const
{
    return m_services->settings()->runInBackground();
}

void UiSettings::setRunInBackground(bool enabled)
{
    m_services->settings()->setRunInBackground(enabled);
}

bool UiSettings::addressBookEnabled() const
{
    return m_services->settings()->addressBookEnabled();
}

void UiSettings::setAddressBookEnabled(bool enabled)
{
    m_services->settings()->setAddressBookEnabled(enabled);
}

bool UiSettings::addressBookAvailable() const
{
    return AddressBook::isSupported();
}

bool UiSettings::notificationsEnabled() const
{
    return m_notificationsEnabled;
}

void UiSettings::setNotificationsEnabled(bool enabled)
{
    if (enabled == m_notificationsEnabled) {
        return;
    }
    m_notificationsEnabled = enabled;
    KConfigGroup group = notificationGroup();
    group.writeEntry("Enabled", enabled);
    group.sync();
    m_services->notifier()->setEnabled(enabled);
    if (!enabled) {
        m_services->notifier()->clearAll();
    }
    Q_EMIT changed();
}

bool UiSettings::notificationPreview() const
{
    return m_services->settings()->notificationPreview() == Settings::Preview::Full;
}

void UiSettings::setNotificationPreview(bool full)
{
    m_services->settings()->setNotificationPreview(full ? Settings::Preview::Full : Settings::Preview::NameOnly);
}

QString UiSettings::notificationPreviewLevel() const
{
    switch (m_services->settings()->notificationPreview()) {
    case Settings::Preview::Full:
        return u"full"_s;
    case Settings::Preview::NameOnly:
        return u"name"_s;
    case Settings::Preview::Hidden:
        break;
    }
    return u"hidden"_s;
}

void UiSettings::setNotificationPreviewLevel(const QString &level)
{
    m_services->settings()->setNotificationPreview(level == u"full" ? Settings::Preview::Full
                                                   : level == u"name" ? Settings::Preview::NameOnly
                                                                      : Settings::Preview::Hidden);
}

bool UiSettings::inlineReply() const
{
    return m_services->settings()->inlineReply();
}

void UiSettings::setInlineReply(bool enabled)
{
    m_services->settings()->setInlineReply(enabled);
}

bool UiSettings::autoCollapseWindow() const
{
    return m_services->settings()->autoCollapseWindow();
}

void UiSettings::setAutoCollapseWindow(bool enabled)
{
    m_services->settings()->setAutoCollapseWindow(enabled);
}

qint64 UiSettings::lastSync() const
{
    const QDateTime t = m_services->scheduler()->lastSync();
    return t.isValid() ? t.toMSecsSinceEpoch() : 0;
}

qint64 UiSettings::nextSync() const
{
    const QDateTime t = m_services->scheduler()->nextSync();
    return t.isValid() ? t.toMSecsSinceEpoch() : 0;
}

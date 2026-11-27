// SPDX-License-Identifier: AGPL-3.0-or-later
#include "UiSettings.h"

#include "log/Log.h"
#include "models/SigmoApi.h"
#include "platform/AddressBook.h"
#include "platform/Settings.h"

#include <QUrl>

using namespace Qt::StringLiterals;

namespace
{
// Default of the core for auto_download_max_bytes.
constexpr qint64 DefaultAutoDownloadBytes = 2 * 1024 * 1024;
}

UiSettings::UiSettings(Settings *settings, SigmoApi *api, QObject *parent)
    : QObject(parent)
    , m_settings(settings)
    , m_api(api)
{
    for (auto signal : {&Settings::syncModeChanged, &Settings::wakeIntervalChanged, &Settings::runInBackgroundChanged,
                        &Settings::addressBookEnabledChanged, &Settings::notificationPreviewChanged,
                        &Settings::inlineReplyChanged, &Settings::autoCollapseWindowChanged,
                        &Settings::notificationsEnabledChanged, &Settings::autoDownloadOnMeteredChanged,
                        &Settings::logLevelChanged, &Settings::logToFileChanged}) {
        connect(m_settings, signal, this, &UiSettings::changed);
    }
    connect(m_settings, &Settings::saveFailed, this, &UiSettings::saveFailed);
    // runInBackground refused (autostart entry not written): the switch has to flip back.
    connect(m_settings, &Settings::saveFailed, this, &UiSettings::changed);
    if (m_api) {
        connect(m_api, &SigmoApi::optionsChanged, this, &UiSettings::changed);
    }
}

QString UiSettings::syncMode() const
{
    return m_settings->syncMode() == Sync::Mode::Sparse ? u"economical"_s : u"persistent"_s;
}

void UiSettings::setSyncMode(const QString &mode)
{
    m_settings->setSyncMode(mode == u"economical" ? Sync::Mode::Sparse : Sync::Mode::Persistent);
}

int UiSettings::wakeupInterval() const
{
    return m_settings->wakeInterval();
}

void UiSettings::setWakeupInterval(int minutes)
{
    m_settings->setWakeInterval(minutes);
}

bool UiSettings::runInBackground() const
{
    return m_settings->runInBackground();
}

void UiSettings::setRunInBackground(bool enabled)
{
    m_settings->setRunInBackground(enabled);
}

bool UiSettings::addressBookEnabled() const
{
    return m_settings->addressBookEnabled();
}

void UiSettings::setAddressBookEnabled(bool enabled)
{
    m_settings->setAddressBookEnabled(enabled);
}

bool UiSettings::addressBookAvailable() const
{
    return AddressBook::isSupported();
}

bool UiSettings::notificationsEnabled() const
{
    return m_settings->notificationsEnabled();
}

void UiSettings::setNotificationsEnabled(bool enabled)
{
    m_settings->setNotificationsEnabled(enabled);
}

QString UiSettings::notificationPreviewLevel() const
{
    switch (m_settings->notificationPreview()) {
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
    m_settings->setNotificationPreview(level == u"full" ? Settings::Preview::Full
                                       : level == u"name" ? Settings::Preview::NameOnly
                                                          : Settings::Preview::Hidden);
}

bool UiSettings::inlineReply() const
{
    return m_settings->inlineReply();
}

void UiSettings::setInlineReply(bool enabled)
{
    m_settings->setInlineReply(enabled);
}

bool UiSettings::autoCollapseWindow() const
{
    return m_settings->autoCollapseWindow();
}

void UiSettings::setAutoCollapseWindow(bool enabled)
{
    m_settings->setAutoCollapseWindow(enabled);
}

qint64 UiSettings::autoDownloadMaxBytes() const
{
    const QVariant v = m_api ? m_api->options().value(u"auto_download_max_bytes"_s) : QVariant();
    return v.isValid() ? v.toLongLong() : DefaultAutoDownloadBytes;
}

void UiSettings::setAutoDownloadMaxBytes(qint64 bytes)
{
    if (m_api && bytes != autoDownloadMaxBytes()) {
        m_api->setOptions({{u"auto_download_max_bytes"_s, std::max<qint64>(0, bytes)}});
    }
}

bool UiSettings::autoDownloadOnMetered() const
{
    return m_settings->autoDownloadOnMetered();
}

void UiSettings::setAutoDownloadOnMetered(bool enabled)
{
    m_settings->setAutoDownloadOnMetered(enabled);
}

QString UiSettings::logLevel() const
{
    return Log::levelName(m_settings->logLevel());
}

void UiSettings::setLogLevel(const QString &level)
{
    m_settings->setLogLevel(Log::levelFromString(level));
}

bool UiSettings::logToFile() const
{
    return m_settings->logToFile();
}

void UiSettings::setLogToFile(bool enabled)
{
    m_settings->setLogToFile(enabled);
}

QString UiSettings::logFile() const
{
    return Log::filePath();
}

bool UiSettings::exportLog(const QUrl &target) const
{
    return target.isLocalFile() && Log::exportTo(target.toLocalFile());
}

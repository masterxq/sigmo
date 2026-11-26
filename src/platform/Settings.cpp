// SPDX-License-Identifier: AGPL-3.0-or-later
#include "Settings.h"

#include <KConfigGroup>
#include <QDir>
#include <QFile>
#include <QLoggingCategory>
#include <QSaveFile>
#include <QStandardPaths>

#include <algorithm>
#include <climits>
#include <cstdlib>

Q_LOGGING_CATEGORY(lcSettings, "sigmo.platform.settings")

using namespace Qt::StringLiterals;

namespace
{
constexpr auto GroupSync = "Sync";
constexpr auto GroupContacts = "Contacts";
constexpr auto GroupNotifications = "Notifications";
constexpr auto GroupWindow = "Window";
constexpr auto GroupGeneral = "General";

QString modeName(Sync::Mode mode)
{
    return mode == Sync::Mode::Sparse ? u"sparse"_s : u"persistent"_s;
}

QString previewName(Settings::Preview p)
{
    switch (p) {
    case Settings::Preview::NameOnly:
        return u"name"_s;
    case Settings::Preview::Hidden:
        return u"hidden"_s;
    case Settings::Preview::Full:
        break;
    }
    return u"full"_s;
}

int nearestInterval(int minutes)
{
    const auto choices = Settings::wakeIntervalChoices();
    if (minutes <= 0) {
        return 0;
    }
    int best = Settings::DefaultWakeInterval;
    int bestDiff = INT_MAX;
    for (int c : choices) {
        if (c > 0 && std::abs(c - minutes) < bestDiff) {
            best = c;
            bestDiff = std::abs(c - minutes);
        }
    }
    return best;
}
}

Settings::Settings(QObject *parent)
    : Settings(KSharedConfig::openConfig(u"sigmorc"_s), parent)
{
}

Settings::Settings(KSharedConfigPtr config, QObject *parent)
    : QObject(parent)
    , m_config(std::move(config))
    , m_autostartDir(QStandardPaths::writableLocation(QStandardPaths::GenericConfigLocation) + u"/autostart"_s)
{
}

template<typename T>
T Settings::read(const char *group, const char *key, const T &fallback) const
{
    return m_config->group(QLatin1String(group)).readEntry(key, fallback);
}

template<typename T>
bool Settings::write(const char *group, const char *key, const T &value)
{
    KConfigGroup g = m_config->group(QLatin1String(group));
    if (g.hasKey(key) && g.readEntry(key, value) == value) {
        return false;
    }
    g.writeEntry(key, value);
    m_config->sync();
    return true;
}

Sync::Mode Settings::syncMode() const
{
    return read(GroupSync, "Mode", u"persistent"_s) == "sparse"_L1 ? Sync::Mode::Sparse : Sync::Mode::Persistent;
}

void Settings::setSyncMode(Sync::Mode mode)
{
    if (mode != syncMode()) {
        write(GroupSync, "Mode", modeName(mode));
        Q_EMIT syncModeChanged();
    }
}

bool Settings::sparseSync() const
{
    return syncMode() == Sync::Mode::Sparse;
}

void Settings::setSparseSync(bool sparse)
{
    setSyncMode(sparse ? Sync::Mode::Sparse : Sync::Mode::Persistent);
}

int Settings::wakeInterval() const
{
    return nearestInterval(read(GroupSync, "WakeInterval", DefaultWakeInterval));
}

void Settings::setWakeInterval(int minutes)
{
    minutes = nearestInterval(minutes);
    if (minutes != wakeInterval()) {
        write(GroupSync, "WakeInterval", minutes);
        Q_EMIT wakeIntervalChanged();
    }
}

QList<int> Settings::wakeIntervalChoices()
{
    return {0, 5, 15, 30, 60};
}

bool Settings::nightStretch() const
{
    return read(GroupSync, "NightStretch", true);
}

void Settings::setNightStretch(bool enabled)
{
    if (enabled != nightStretch()) {
        write(GroupSync, "NightStretch", enabled);
        Q_EMIT nightStretchChanged();
    }
}

int Settings::nightStartHour() const
{
    return std::clamp(read(GroupSync, "NightStart", 23), 0, 23);
}

void Settings::setNightStartHour(int hour)
{
    hour = std::clamp(hour, 0, 23);
    if (hour != nightStartHour()) {
        write(GroupSync, "NightStart", hour);
        Q_EMIT nightHoursChanged();
    }
}

int Settings::nightEndHour() const
{
    return std::clamp(read(GroupSync, "NightEnd", 7), 0, 23);
}

void Settings::setNightEndHour(int hour)
{
    hour = std::clamp(hour, 0, 23);
    if (hour != nightEndHour()) {
        write(GroupSync, "NightEnd", hour);
        Q_EMIT nightHoursChanged();
    }
}

bool Settings::lowBatteryStretch() const
{
    return read(GroupSync, "LowBatteryStretch", true);
}

void Settings::setLowBatteryStretch(bool enabled)
{
    if (enabled != lowBatteryStretch()) {
        write(GroupSync, "LowBatteryStretch", enabled);
        Q_EMIT lowBatteryStretchChanged();
    }
}

bool Settings::addressBookEnabled() const
{
    return read(GroupContacts, "AddressBook", false);
}

void Settings::setAddressBookEnabled(bool enabled)
{
    if (enabled != addressBookEnabled()) {
        write(GroupContacts, "AddressBook", enabled);
        Q_EMIT addressBookEnabledChanged();
    }
}

QString Settings::defaultCallingCode() const
{
    return read(GroupContacts, "DefaultCallingCode", QString());
}

void Settings::setDefaultCallingCode(const QString &code)
{
    QString normalized;
    for (QChar c : code) {
        if (c.isDigit()) {
            normalized.append(c);
        }
    }
    // "0049" (international prefix) and "+49" mean the same.
    while (normalized.startsWith(u'0')) {
        normalized.remove(0, 1);
    }
    if (!normalized.isEmpty()) {
        normalized.prepend(u'+');
    }
    if (normalized != defaultCallingCode()) {
        write(GroupContacts, "DefaultCallingCode", normalized);
        Q_EMIT defaultCallingCodeChanged();
    }
}

Settings::Preview Settings::notificationPreview() const
{
    const QString v = read(GroupNotifications, "Preview", u"name"_s);
    if (v == "full"_L1) {
        return Preview::Full;
    }
    if (v == "hidden"_L1) {
        return Preview::Hidden;
    }
    return Preview::NameOnly;
}

void Settings::setNotificationPreview(Preview preview)
{
    if (preview != notificationPreview()) {
        write(GroupNotifications, "Preview", previewName(preview));
        Q_EMIT notificationPreviewChanged();
    }
}

bool Settings::inlineReply() const
{
    return read(GroupNotifications, "InlineReply", false);
}

void Settings::setInlineReply(bool enabled)
{
    if (enabled != inlineReply()) {
        write(GroupNotifications, "InlineReply", enabled);
        Q_EMIT inlineReplyChanged();
    }
}

bool Settings::autoCollapseWindow() const
{
    return read(GroupWindow, "AutoCollapse", true);
}

void Settings::setAutoCollapseWindow(bool enabled)
{
    if (enabled != autoCollapseWindow()) {
        write(GroupWindow, "AutoCollapse", enabled);
        Q_EMIT autoCollapseWindowChanged();
    }
}

int Settings::windowReleaseDelay() const
{
    return std::max(0, read(GroupWindow, "ReleaseDelay", 120));
}

void Settings::setWindowReleaseDelay(int seconds)
{
    seconds = std::max(0, seconds);
    if (seconds != windowReleaseDelay()) {
        write(GroupWindow, "ReleaseDelay", seconds);
        Q_EMIT windowReleaseDelayChanged();
    }
}

bool Settings::runInBackground() const
{
    return read(GroupGeneral, "RunInBackground", true);
}

void Settings::setRunInBackground(bool enabled)
{
    if (enabled != runInBackground()) {
        write(GroupGeneral, "RunInBackground", enabled);
        writeAutostartEntry(enabled);
        Q_EMIT runInBackgroundChanged();
    }
}

void Settings::setAutostartDirectory(const QString &dir)
{
    m_autostartDir = dir;
}

QString Settings::autostartEntryPath() const
{
    return m_autostartDir + u"/org.sigmo.Sigmo.desktop"_s;
}

void Settings::writeAutostartEntry(bool enabled)
{
    // A user entry with the same name overrides the one in /etc/xdg/autostart (if installed).
    if (!QDir().mkpath(m_autostartDir)) {
        qCWarning(lcSettings) << "cannot create" << m_autostartDir;
        return;
    }
    QSaveFile f(autostartEntryPath());
    if (!f.open(QIODevice::WriteOnly)) {
        qCWarning(lcSettings) << "cannot write" << f.fileName();
        return;
    }
    QByteArray content =
        "[Desktop Entry]\n"
        "Type=Application\n"
        "Name=Sigmo\n"
        "Exec=sigmo --background\n"
        "Icon=org.sigmo.Sigmo\n"
        "NoDisplay=true\n"
        "X-KDE-autostart-phase=2\n";
    content += enabled ? "X-GNOME-Autostart-enabled=true\n" : "Hidden=true\nX-GNOME-Autostart-enabled=false\n";
    f.write(content);
    if (!f.commit()) {
        qCWarning(lcSettings) << "cannot write" << f.fileName();
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "log/Log.h"
#include "sync/SyncPorts.h"

#include <KSharedConfig>
#include <QList>
#include <QObject>

// Persistent user settings (sigmorc), the one store for every setting of the program. Every setter writes through
// immediately; when the file cannot be written, saveFailed() tells (the value stays in effect for this run).
// QML reaches the settings through UiSettings.
class Settings : public QObject
{
    Q_OBJECT

public:
    enum class Preview {
        Full, // sender and text
        NameOnly, // sender, no text
        Hidden, // neither sender nor text
    };
    Q_ENUM(Preview)

    static constexpr int DefaultWakeInterval = 15;

    // config defaults to KSharedConfig::openConfig("sigmorc").
    explicit Settings(QObject *parent = nullptr);
    explicit Settings(KSharedConfigPtr config, QObject *parent = nullptr);

    Sync::Mode syncMode() const;
    void setSyncMode(Sync::Mode mode);

    // Minutes; one of wakeIntervalChoices(), 0 = no scheduled wakeups.
    int wakeInterval() const;
    void setWakeInterval(int minutes);
    static QList<int> wakeIntervalChoices();

    bool nightStretch() const;
    void setNightStretch(bool enabled);
    int nightStartHour() const;
    void setNightStartHour(int hour);
    int nightEndHour() const;
    void setNightEndHour(int hour);
    bool lowBatteryStretch() const;
    void setLowBatteryStretch(bool enabled);

    bool addressBookEnabled() const;
    void setAddressBookEnabled(bool enabled);
    // "+49"; empty means: derive from the account's own number.
    QString defaultCallingCode() const;
    void setDefaultCallingCode(const QString &code);

    // Notifications for new messages at all (problem notifications are always shown).
    bool notificationsEnabled() const;
    void setNotificationsEnabled(bool enabled);
    // Default NameOnly: the Plasma Mobile lock screen shows notification bodies in full.
    Preview notificationPreview() const;
    void setNotificationPreview(Preview preview);
    // Reply from inside the notification. Default off (Plasma Mobile 6.7 drops inline replies).
    bool inlineReply() const;
    void setInlineReply(bool enabled);

    bool autoCollapseWindow() const;
    void setAutoCollapseWindow(bool enabled);
    // Seconds the QML engine is kept after the window was closed.
    int windowReleaseDelay() const;
    void setWindowReleaseDelay(int seconds);

    // Start hidden at login. Writes or removes a user autostart entry overriding the system one; when that entry
    // cannot be written the setting is left unchanged and saveFailed() is emitted.
    bool runInBackground() const;
    void setRunInBackground(bool enabled);

    // Automatic downloads (images, stickers, voice notes) also on metered networks. Default on.
    bool autoDownloadOnMetered() const;
    void setAutoDownloadOnMetered(bool enabled);

    // Diagnostics: log level and whether the log is also written to a file (see Log.h).
    Log::Level logLevel() const;
    void setLogLevel(Log::Level level);
    bool logToFile() const;
    void setLogToFile(bool enabled);
    // Key for the log pseudonyms; created on first use.
    QByteArray logSalt();
    // Directory for the user autostart entry; defaults to $XDG_CONFIG_HOME/autostart.
    void setAutostartDirectory(const QString &dir);
    QString autostartEntryPath() const;

Q_SIGNALS:
    void syncModeChanged();
    void wakeIntervalChanged();
    void nightStretchChanged();
    void nightHoursChanged();
    void lowBatteryStretchChanged();
    void addressBookEnabledChanged();
    void defaultCallingCodeChanged();
    void notificationPreviewChanged();
    void inlineReplyChanged();
    void autoCollapseWindowChanged();
    void windowReleaseDelayChanged();
    void runInBackgroundChanged();
    void notificationsEnabledChanged();
    void autoDownloadOnMeteredChanged();
    void logLevelChanged();
    void logToFileChanged();
    // The settings file (or the autostart entry) could not be written.
    void saveFailed();

private:
    template<typename T>
    T read(const char *group, const char *key, const T &fallback) const;
    template<typename T>
    bool write(const char *group, const char *key, const T &value);
    bool writeAutostartEntry(bool enabled);

    KSharedConfigPtr m_config;
    QString m_autostartDir;
};

// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "sync/SyncPorts.h"

#include <KSharedConfig>
#include <QList>
#include <QObject>

// Persistent user settings (sigmorc), exposed as properties for QML. Every setter writes through immediately.
class Settings : public QObject
{
    Q_OBJECT
    // Sync
    Q_PROPERTY(Sync::Mode syncMode READ syncMode WRITE setSyncMode NOTIFY syncModeChanged)
    Q_PROPERTY(bool sparseSync READ sparseSync WRITE setSparseSync NOTIFY syncModeChanged)
    Q_PROPERTY(int wakeInterval READ wakeInterval WRITE setWakeInterval NOTIFY wakeIntervalChanged)
    Q_PROPERTY(QList<int> wakeIntervalChoices READ wakeIntervalChoices CONSTANT)
    Q_PROPERTY(bool nightStretch READ nightStretch WRITE setNightStretch NOTIFY nightStretchChanged)
    Q_PROPERTY(int nightStartHour READ nightStartHour WRITE setNightStartHour NOTIFY nightHoursChanged)
    Q_PROPERTY(int nightEndHour READ nightEndHour WRITE setNightEndHour NOTIFY nightHoursChanged)
    Q_PROPERTY(bool lowBatteryStretch READ lowBatteryStretch WRITE setLowBatteryStretch NOTIFY lowBatteryStretchChanged)
    // Contacts
    Q_PROPERTY(bool addressBookEnabled READ addressBookEnabled WRITE setAddressBookEnabled NOTIFY addressBookEnabledChanged)
    Q_PROPERTY(QString defaultCallingCode READ defaultCallingCode WRITE setDefaultCallingCode NOTIFY defaultCallingCodeChanged)
    // Notifications
    Q_PROPERTY(Preview notificationPreview READ notificationPreview WRITE setNotificationPreview NOTIFY notificationPreviewChanged)
    Q_PROPERTY(bool inlineReply READ inlineReply WRITE setInlineReply NOTIFY inlineReplyChanged)
    // Window and process
    Q_PROPERTY(bool autoCollapseWindow READ autoCollapseWindow WRITE setAutoCollapseWindow NOTIFY autoCollapseWindowChanged)
    Q_PROPERTY(int windowReleaseDelay READ windowReleaseDelay WRITE setWindowReleaseDelay NOTIFY windowReleaseDelayChanged)
    Q_PROPERTY(bool runInBackground READ runInBackground WRITE setRunInBackground NOTIFY runInBackgroundChanged)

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
    bool sparseSync() const;
    void setSparseSync(bool sparse);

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

    // Start hidden at login. Writes or removes a user autostart entry overriding the system one.
    bool runInBackground() const;
    void setRunInBackground(bool enabled);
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

private:
    template<typename T>
    T read(const char *group, const char *key, const T &fallback) const;
    template<typename T>
    bool write(const char *group, const char *key, const T &value);
    void writeAutostartEntry(bool enabled);

    KSharedConfigPtr m_config;
    QString m_autostartDir;
};

// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>

class Settings;
class SigmoApi;

// Settings object for the settings page (Sigmo.settings): property names and types the UI binds to, mapped onto the
// one settings store (Settings) and, for options the core keeps, onto the core (SigmoApi options).
class UiSettings : public QObject
{
    Q_OBJECT
    // Sync: "persistent" or "economical"
    Q_PROPERTY(QString syncMode READ syncMode WRITE setSyncMode NOTIFY changed)
    Q_PROPERTY(int wakeupInterval READ wakeupInterval WRITE setWakeupInterval NOTIFY changed)
    Q_PROPERTY(bool runInBackground READ runInBackground WRITE setRunInBackground NOTIFY changed)
    // Contacts
    Q_PROPERTY(bool addressBookEnabled READ addressBookEnabled WRITE setAddressBookEnabled NOTIFY changed)
    Q_PROPERTY(bool addressBookAvailable READ addressBookAvailable CONSTANT)
    // Notifications; preview level "full", "name", "hidden"
    Q_PROPERTY(bool notificationsEnabled READ notificationsEnabled WRITE setNotificationsEnabled NOTIFY changed)
    Q_PROPERTY(QString notificationPreviewLevel READ notificationPreviewLevel WRITE setNotificationPreviewLevel NOTIFY changed)
    Q_PROPERTY(bool inlineReply READ inlineReply WRITE setInlineReply NOTIFY changed)
    // Window
    Q_PROPERTY(bool autoCollapseWindow READ autoCollapseWindow WRITE setAutoCollapseWindow NOTIFY changed)
    // Media: automatic downloads up to this size in bytes (0 = none; kept by the core), also on metered networks.
    Q_PROPERTY(qint64 autoDownloadMaxBytes READ autoDownloadMaxBytes WRITE setAutoDownloadMaxBytes NOTIFY changed)
    Q_PROPERTY(bool autoDownloadOnMetered READ autoDownloadOnMetered WRITE setAutoDownloadOnMetered NOTIFY changed)
    // Diagnostics: "quiet", "normal", "debug", "trace"; logToFile keeps an anonymised log in logFile.
    Q_PROPERTY(QString logLevel READ logLevel WRITE setLogLevel NOTIFY changed)
    Q_PROPERTY(bool logToFile READ logToFile WRITE setLogToFile NOTIFY changed)
    Q_PROPERTY(QString logFile READ logFile CONSTANT)

public:
    UiSettings(Settings *settings, SigmoApi *api, QObject *parent = nullptr);

    QString syncMode() const;
    void setSyncMode(const QString &mode);
    int wakeupInterval() const;
    void setWakeupInterval(int minutes);
    bool runInBackground() const;
    void setRunInBackground(bool enabled);
    bool addressBookEnabled() const;
    void setAddressBookEnabled(bool enabled);
    bool addressBookAvailable() const;
    bool notificationsEnabled() const;
    void setNotificationsEnabled(bool enabled);
    QString notificationPreviewLevel() const;
    void setNotificationPreviewLevel(const QString &level);
    bool inlineReply() const;
    void setInlineReply(bool enabled);
    bool autoCollapseWindow() const;
    void setAutoCollapseWindow(bool enabled);
    qint64 autoDownloadMaxBytes() const;
    void setAutoDownloadMaxBytes(qint64 bytes);
    bool autoDownloadOnMetered() const;
    void setAutoDownloadOnMetered(bool enabled);
    QString logLevel() const;
    void setLogLevel(const QString &level);
    bool logToFile() const;
    void setLogToFile(bool enabled);
    QString logFile() const;

    // Copies the anonymised log to a file the user picked (file:// URL). False when there is none or on error.
    Q_INVOKABLE bool exportLog(const QUrl &target) const;

Q_SIGNALS:
    void changed();
    // A setting could not be saved.
    void saveFailed();

private:
    Settings *m_settings;
    SigmoApi *m_api;
};

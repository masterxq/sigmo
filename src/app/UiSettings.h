// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>

class Services;

// Settings object for the settings page: property names and types the UI binds to, mapped onto the platform
// Settings, the scheduler and the notifier.
class UiSettings : public QObject
{
    Q_OBJECT
    // "persistent" or "economical"
    Q_PROPERTY(QString syncMode READ syncMode WRITE setSyncMode NOTIFY changed)
    Q_PROPERTY(int wakeupInterval READ wakeupInterval WRITE setWakeupInterval NOTIFY changed)
    Q_PROPERTY(bool runInBackground READ runInBackground WRITE setRunInBackground NOTIFY changed)
    Q_PROPERTY(bool addressBookEnabled READ addressBookEnabled WRITE setAddressBookEnabled NOTIFY changed)
    Q_PROPERTY(bool addressBookAvailable READ addressBookAvailable CONSTANT)
    Q_PROPERTY(bool notificationsEnabled READ notificationsEnabled WRITE setNotificationsEnabled NOTIFY changed)
    // true: sender and text; false: sender only
    Q_PROPERTY(bool notificationPreview READ notificationPreview WRITE setNotificationPreview NOTIFY changed)
    // "full", "name", "hidden"
    Q_PROPERTY(QString notificationPreviewLevel READ notificationPreviewLevel WRITE setNotificationPreviewLevel NOTIFY changed)
    Q_PROPERTY(bool inlineReply READ inlineReply WRITE setInlineReply NOTIFY changed)
    Q_PROPERTY(bool autoCollapseWindow READ autoCollapseWindow WRITE setAutoCollapseWindow NOTIFY changed)
    Q_PROPERTY(qint64 lastSync READ lastSync NOTIFY changed)
    Q_PROPERTY(qint64 nextSync READ nextSync NOTIFY changed)

public:
    explicit UiSettings(Services *services, QObject *parent = nullptr);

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
    bool notificationPreview() const;
    void setNotificationPreview(bool full);
    QString notificationPreviewLevel() const;
    void setNotificationPreviewLevel(const QString &level);
    bool inlineReply() const;
    void setInlineReply(bool enabled);
    bool autoCollapseWindow() const;
    void setAutoCollapseWindow(bool enabled);
    qint64 lastSync() const;
    qint64 nextSync() const;

Q_SIGNALS:
    void changed();

private:
    Services *m_services;
    bool m_notificationsEnabled = true;
};

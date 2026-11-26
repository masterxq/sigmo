// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>

// Stand-in for the platform settings object. Property names are what the settings page binds to; the real
// object (platform track) must offer the same names and types.
class MockSettings : public QObject
{
    Q_OBJECT
    // "persistent": stay connected in the background; "economical": fetch only on wakeups.
    Q_PROPERTY(QString syncMode MEMBER m_syncMode NOTIFY changed)
    // Minutes between scheduled wakeups while asleep, 0 = off.
    Q_PROPERTY(int wakeupInterval MEMBER m_wakeupInterval NOTIFY changed)
    Q_PROPERTY(bool runInBackground MEMBER m_runInBackground NOTIFY changed)
    Q_PROPERTY(bool addressBookEnabled MEMBER m_addressBookEnabled NOTIFY changed)
    Q_PROPERTY(bool addressBookAvailable MEMBER m_addressBookAvailable CONSTANT)
    Q_PROPERTY(bool notificationsEnabled MEMBER m_notificationsEnabled NOTIFY changed)
    // Show sender and text in notifications (otherwise "New message").
    Q_PROPERTY(bool notificationPreview MEMBER m_notificationPreview NOTIFY changed)
    // "full" | "name" | "hidden"
    Q_PROPERTY(QString notificationPreviewLevel MEMBER m_previewLevel NOTIFY changed)
    Q_PROPERTY(bool inlineReply MEMBER m_inlineReply NOTIFY changed)
    // Collapse the chat list in wide windows when a chat opens.
    Q_PROPERTY(bool autoCollapseWindow MEMBER m_autoCollapse NOTIFY changed)
    // Next scheduled fetch (ms since epoch), 0 = none.
    Q_PROPERTY(qint64 nextSync MEMBER m_nextSync NOTIFY changed)
    // Time of the last completed fetch (ms since epoch), 0 = unknown.
    Q_PROPERTY(qint64 lastSync MEMBER m_lastSync NOTIFY changed)

public:
    using QObject::QObject;

Q_SIGNALS:
    void changed();

private:
    QString m_syncMode = QStringLiteral("persistent");
    int m_wakeupInterval = 15;
    bool m_runInBackground = true;
    bool m_addressBookEnabled = false;
    bool m_addressBookAvailable = true;
    bool m_notificationsEnabled = true;
    bool m_notificationPreview = true;
    qint64 m_lastSync = 0;
    QString m_previewLevel = QStringLiteral("name");
    bool m_inlineReply = true;
    bool m_autoCollapse = true;
    qint64 m_nextSync = 0;
};

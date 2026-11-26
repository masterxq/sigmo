// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QJsonObject>
#include <QObject>
#include <QPointer>

class CoreBackend;
class QAction;
class KStatusNotifierItem;
class LauncherBadge;

// Unread indicator: a StatusNotifierItem (Passive without unread messages, NeedsAttention with count in the tooltip)
// plus the launcher badge. Clicking the item asks for the window (no associated window is set, so the item never
// hides a visible window by itself). The context menu offers the chat with the most unread messages. Requires a
// QApplication (the item's menu is a QMenu).
class TrayIndicator : public QObject
{
    Q_OBJECT
    Q_PROPERTY(int unreadCount READ unreadCount WRITE setUnreadCount NOTIFY unreadCountChanged)

public:
    // core may be null; then setUnreadCount() must be called from outside.
    explicit TrayIndicator(CoreBackend *core, QObject *parent = nullptr);
    // For tests: badge is used instead of a session bus one (not owned).
    TrayIndicator(CoreBackend *core, LauncherBadge *badge, QObject *parent = nullptr);
    ~TrayIndicator() override;

    int unreadCount() const;
    KStatusNotifierItem *item() const;
    // Chat with the most unread messages (ties: most recent), from the core's thread list. Empty if none.
    QString mostUnreadThread() const;

public Q_SLOTS:
    void setUnreadCount(int count);
    // Something keeps Sigmo from receiving messages: attention state, warning overlay and the text in the tooltip
    // until cleared with an empty text.
    void setProblem(const QString &text);
    // Connected to CoreBackend::event by the constructor: handles "unread_total".
    void handleCoreEvent(const QString &type, const QJsonObject &payload);

Q_SIGNALS:
    void unreadCountChanged(int count);
    // token is an XDG activation token for raising the window (may be empty).
    void activateRequested(const QString &activationToken);
    void openThreadRequested(const QString &thread, const QString &activationToken);

private:
    void update();

    QPointer<CoreBackend> m_core;
    KStatusNotifierItem *m_item;
    QAction *m_openUnread;
    LauncherBadge *m_badge;
    int m_count = 0;
    QString m_problem;
};

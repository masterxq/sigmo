// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "Settings.h"

#include <QHash>
#include <QJsonObject>
#include <QList>
#include <QObject>
#include <QPointer>

class AddressBook;
class CoreBackend;
class KNotification;

// One KNotification per chat. New messages of a chat update (replace) its notification instead of stacking. Actions:
// "Mark as Read", "Reply" and a click that opens the chat (openThread). notify_clear from the core withdraws the
// chat's notification.
//
// "Reply" is a plain action by default (replyRequested: open the chat with the input focused). Inline replies
// (KNotificationReplyAction) are opt-in: Plasma Mobile 6.7 shows the field but drops the text, and its popups hide
// all other buttons when a reply action is present.
class Notifier : public QObject
{
    Q_OBJECT
public:
    struct Entry {
        QString sender;
        QString body;
    };
    struct Content {
        QString title;
        QString text;
        bool showAvatar = false;
        bool allowReply = false;
    };

    // Lines kept per chat; older ones are summarised in the count.
    static constexpr int MaxLines = 5;

    // core may be null; reply and "mark as read" then only emit signals.
    explicit Notifier(CoreBackend *core, QObject *parent = nullptr);
    ~Notifier() override;

    void setPreview(Settings::Preview preview);
    Settings::Preview preview() const;
    // Chat currently shown in a visible window; its messages are not notified. Empty for none.
    void setActiveThread(const QString &thread);
    // Use KNotificationReplyAction instead of the plain "Reply" action. Default off.
    void setInlineReply(bool enabled);
    // When disabled, no new notifications are shown; existing ones can still be cleared.
    void setEnabled(bool enabled);
    bool isEnabled() const;
    bool inlineReply() const;
    // Component name for the notifyrc file (default "sigmo").
    void setComponentName(const QString &name);
    // Phone book for contact names (it has precedence over Signal profile names, as in the chat list). Optional.
    void setAddressBook(AddressBook *book);

    // Readable text for a notification body: the core sends the MIME type of the first attachment when a message
    // has no text ("image/jpeg" -> "📷 Photo"); other text is returned unchanged.
    static QString bodyText(const QString &body);
    // Display name as the core sent it, or "Unknown" when it is only the ACI (a UUID).
    static QString nameText(const QString &name);

    // Chats with a notification on screen.
    QStringList activeThreads() const;

    // Builds title and text. threadTitle is the chat name, group chats prefix each line with its sender.
    static Content compose(const QString &threadTitle, bool group, const QList<Entry> &entries, int total, Settings::Preview preview);

public Q_SLOTS:
    // Connected to CoreBackend::event by the constructor: handles "notify" and "notify_clear".
    void handleCoreEvent(const QString &type, const QJsonObject &payload);
    void show(const QJsonObject &notify);
    void clearThread(const QString &thread);
    void clearAll();
    // Something keeps Sigmo from receiving messages (e.g. the start in the background failed). One persistent
    // notification (event "error"); a click emits problemActivated. Shown even when notifications are disabled.
    void showProblem(const QString &title, const QString &text);
    void clearProblem();

Q_SIGNALS:
    // The user clicked the notification. token is an XDG activation token for raising the window (may be empty).
    void openThread(const QString &thread, const QString &activationToken);
    // Plain "Reply" action: open the chat with the message input focused.
    void replyRequested(const QString &thread, const QString &activationToken);
    // An inline reply was sent.
    void replied(const QString &thread, const QString &text);
    void markedRead(const QString &thread);
    // The problem notification was clicked.
    void problemActivated(const QString &activationToken);

private:
    struct Note {
        QPointer<KNotification> notification;
        QList<Entry> entries;
        int total = 0;
        qint64 lastMessageId = 0;
        QString thread;
        QString title;
        QString avatar;
        bool group = false;
    };

    void present(const QString &key, Note &note);
    void reply(const QString &key, const QString &text);
    void markRead(const QString &key);
    QString keyFor(const QString &thread) const;

    QString phoneBookName(const QString &aci) const;

    QPointer<CoreBackend> m_core;
    QPointer<AddressBook> m_addressBook;
    Settings::Preview m_preview = Settings::Preview::NameOnly;
    bool m_inlineReply = false;
    QString m_activeThread;
    QString m_componentName;
    QHash<QString, Note> m_notes;
    QPointer<KNotification> m_problem;
    bool m_enabled = true;
};

// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "Settings.h"

#include <QHash>
#include <QJsonObject>
#include <QList>
#include <QObject>
#include <QPointer>
#include <QSet>
#include <QTimer>

class ContactDirectory;
class CoreBackend;
class KNotification;

// One KNotification per chat. A new message of a chat replaces its notification instead of stacking. Actions:
// "Mark as Read", "Reply" and a click that opens the chat (openThread). notify_clear from the core withdraws the
// chat's notification. With the preview "hidden" all chats share one notification without names; its actions act on
// every chat it counts.
//
// Calls (core event call_state): a call ringing here gets a notification of category "call.incoming" with critical
// urgency, "Accept" and "Decline"; its event "call" plays the ringtone in a loop until the ringing ends (answered,
// declined, ended or answered elsewhere); a group call names who lets it ring. A call that rang here unanswered
// leaves a "missed call" notification per chat with "Call back", a group call that someone else started and that
// does not ring here (notify kind "group_call") one with "Join"; both are withdrawn with the chat's notifications.
// Calls ring also when message notifications are off (own event and category, as Signal); a missed or started call
// is a message notification and follows their rules. Whether a call in a muted chat rings or is announced, the core
// decides (it does not announce a call that must not ring).
//
// "Reply" is a plain action by default (replyRequested: open the chat with the input focused). Inline replies
// (KNotificationReplyAction) are opt-in: Plasma Mobile 6.7 shows the field but drops the text, and its popups hide
// all other buttons when a reply action is present. An inline reply that the core does not accept is reported with
// a notification of its own.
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
        // For the lock screen: only that there is something new.
        QString publicSummary;
        bool showAvatar = false;
        bool allowReply = false;
    };

    // Lines kept per chat; older ones are summarised in the count.
    static constexpr int MaxLines = 5;

    // core may be null; reply and "mark as read" then only emit signals.
    explicit Notifier(CoreBackend *core, QObject *parent = nullptr);
    // Leaves messages, missed calls and problems on screen; a ringing call and a group call to join go.
    ~Notifier() override;

    void setPreview(Settings::Preview preview);
    Settings::Preview preview() const;
    // Chat currently shown in a visible window; its messages are not notified. Empty for none.
    void setActiveThread(const QString &thread);
    // Use KNotificationReplyAction instead of the plain "Reply" action. Default off.
    void setInlineReply(bool enabled);
    bool inlineReply() const;
    // When disabled, no new notifications are shown; existing ones can still be cleared.
    void setEnabled(bool enabled);
    bool isEnabled() const;
    // Names and pictures (phone book first, as in the chat list). Optional: without it the core's names are used.
    void setContacts(ContactDirectory *contacts);

    // Keys of the notifications on screen: thread ids, or "*" for the shared one of the hidden preview.
    QStringList activeThreads() const;

    // Builds title and text. threadTitle is the chat name, group chats prefix each line with its sender.
    static Content compose(const QString &threadTitle, bool group, const QList<Entry> &entries, int total, Settings::Preview preview);

public Q_SLOTS:
    // Connected to CoreBackend::event by the constructor: handles "notify", "notify_clear", "call_state", signing
    // out and results of replies.
    void handleCoreEvent(const QString &type, const QJsonObject &payload);
    void show(const QJsonObject &notify);
    // A call_state of the core: rings for state "incoming", stops for any other, notes a missed call.
    void showCall(const QJsonObject &call);
    void clearThread(const QString &thread);
    void clearAll();
    // Something keeps Sigmo from receiving or sending messages (start-up failed, a check is required). One persistent
    // notification (event "error"); a click emits problemActivated. Shown even when notifications are disabled.
    void showProblem(const QString &title, const QString &text);
    void clearProblem();
    // Something the user did or expects did not work (a reply or message not sent). A click opens the chat, or the
    // window when thread is empty. Shown even when notifications are disabled.
    void showFailure(const QString &title, const QString &text, const QString &thread = {});

Q_SIGNALS:
    // The user clicked the notification. token is an XDG activation token for raising the window (may be empty).
    void openThread(const QString &thread, const QString &activationToken);
    // Plain "Reply" action: open the chat with the message input focused.
    void replyRequested(const QString &thread, const QString &activationToken);
    // The problem notification was clicked.
    void problemActivated(const QString &activationToken);
    // Ringing notification: accepted (video: it was a video call), declined, or clicked to see the call.
    void acceptCallRequested(const QString &callId, bool video, const QString &activationToken);
    void declineCallRequested(const QString &callId);
    void openCallRequested(const QString &activationToken);
    // "Call back" on a missed call, "Join" on a group call: a call in the chat (a group's joins its running one).
    void callBackRequested(const QString &thread, bool video, const QString &activationToken);

private:
    struct Chat {
        qint64 lastMessageId = 0;
        int count = 0;
    };
    struct Note {
        QPointer<KNotification> notification;
        // Newest lines; empty for the shared notification of the hidden preview.
        QList<Entry> entries;
        // Chats counted in this notification (one, or several for the hidden preview), in order of arrival.
        QHash<QString, Chat> chats;
        QString lastThread;
        QString title;
        QString avatar;
        bool group = false;
        int total() const;
    };

    // alert: a new message (a new notification with popup and sound); otherwise the text changes silently.
    void present(const QString &key, Note &note, bool alert);
    void reply(const QString &key, const QString &text);
    void markRead(const QString &key);
    // The account and its chats are gone from this device. (An unlinked device keeps its chats and notifications.)
    void signedOut();
    QString keyFor(const QString &thread) const;
    QString titleFor(const QString &thread, const QString &coreTitle) const;
    QString senderFor(const QString &author, const QString &coreName) const;
    // Name for a mention: the own profile name for ourselves, else the contact's name.
    QString mentionName(const QString &aci) const;
    // Caller name and picture as the preview setting allows.
    void setCaller(KNotification *n, const QString &thread);
    // ringer: the name of who lets a group call ring, else empty.
    void ring(const QString &callId, const QString &thread, bool video, const QString &ringer);
    void stopRinging();
    void showMissedCall(const QString &thread, bool video);
    // Someone else started a call in the group thread (starter: their name).
    void showGroupCall(const QString &thread, const QString &starter);
    // A call notification of the chat (missed, started) with "Open" and an action that calls (callText).
    // publicSummary: the title without names, for the lock screen.
    void showCallNote(const QString &event, const QString &thread, const QString &title, const QString &publicSummary,
                      const QString &callText, bool video);

    QPointer<CoreBackend> m_core;
    QPointer<ContactDirectory> m_contacts;
    Settings::Preview m_preview = Settings::Preview::NameOnly;
    bool m_inlineReply = false;
    QString m_activeThread;
    QHash<QString, Note> m_notes;
    // Notes with new messages, presented together when m_coalesce fires.
    QSet<QString> m_due;
    QTimer m_coalesce;
    // Inline replies in flight: command id -> thread.
    QHash<qint64, QString> m_replies;
    QPointer<KNotification> m_problem;
    QPointer<KNotification> m_ring;
    QString m_ringCallId;
    // Missed or started calls per chat.
    QHash<QString, QPointer<KNotification>> m_callNotes;
    bool m_enabled = true;
};

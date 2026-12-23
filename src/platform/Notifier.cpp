// SPDX-License-Identifier: AGPL-3.0-or-later
#include "Notifier.h"

#include "ContactDirectory.h"
#include "MessageText.h"
#include "bridge/CoreBackend.h"
#include "log/LogCategories.h"

#include <KLocalizedString>
#include <KNotification>
#include <KNotificationReplyAction>
#include <QDateTime>
#include <QFileInfo>
#include <QJsonArray>
#include <QPixmap>
#include <QUuid>

using namespace Qt::StringLiterals;

namespace
{
// In hidden preview mode all chats share one notification.
const QString HiddenKey = u"*"_s;
const QString ComponentName = u"sigmo"_s;
// What the lock screen may show.
const QString PublicSummaryHint = u"x-kde-public-summary"_s;
// Events of notifications that are only true while Sigmo runs.
const QString RingEvent = u"call"_s;
const QString GroupCallEvent = u"groupCall"_s;
const QString ErrorEvent = u"error"_s;

QString needsAttention()
{
    return i18nc("on the lock screen: Sigmo has a problem", "Needs attention");
}

// Notifications that stay usable after their popup: Plasma Mobile (6.7) expires a notification when its popup
// closes, which removes its actions in the drawer and closes the KNotification here, so it could neither be tapped
// nor withdrawn after reading. "resident" makes the shell only hide the popup; Sigmo closes the notification itself
// (read, muted, deleted, action used) and the user can still swipe it away.
KNotification *createResident(const QString &eventId, QObject *parent)
{
    auto *n = new KNotification(eventId, KNotification::CloseOnTimeout, parent);
    n->setComponentName(ComponentName);
    n->setHint(u"resident"_s, true);
    return n;
}

// KNotification ignores close() while the server has not answered Notify yet (no D-Bus id) and keeps the
// notification open; repeat until the server confirms with NotificationClosed, which deletes n.
void closeReliably(KNotification *n, int attempt = 0)
{
    n->close();
    constexpr int Attempts = 10;
    if (attempt < Attempts) {
        QTimer::singleShot(500, n, [n, attempt] {
            closeReliably(n, attempt + 1);
        });
    }
}

// New messages within this time form one alert (a burst after waking up gives one popup per chat).
constexpr int CoalesceMs = 250;
}

int Notifier::Note::total() const
{
    int n = 0;
    for (const Chat &c : chats) {
        n += c.count;
    }
    return n;
}

Notifier::Notifier(CoreBackend *core, QObject *parent)
    : QObject(parent)
    , m_core(core)
{
    if (m_core) {
        connect(m_core, &CoreBackend::event, this, &Notifier::handleCoreEvent);
    }
    m_coalesce.setSingleShot(true);
    m_coalesce.setInterval(CoalesceMs);
    connect(&m_coalesce, &QTimer::timeout, this, [this] {
        const QSet<QString> due = std::exchange(m_due, {});
        for (const QString &key : due) {
            auto it = m_notes.find(key);
            if (it != m_notes.end()) {
                present(key, *it, true);
            }
        }
    });
}

Notifier::~Notifier()
{
    // Quitting is no reason to withdraw what is still unread, missed or broken: the shell keeps the default action and
    // starts the application of the desktop entry. KNotification closes itself on the server when it is destroyed, so
    // these objects are left to the end of the process. A call must not go on ringing, nor offer to join it.
    const auto open = findChildren<KNotification *>(Qt::FindDirectChildrenOnly);
    for (KNotification *n : open) {
        if (n->eventId() != RingEvent && n->eventId() != GroupCallEvent) {
            n->setParent(nullptr);
        }
    }
}

void Notifier::setContacts(ContactDirectory *contacts)
{
    m_contacts = contacts;
}

void Notifier::setPreview(Settings::Preview preview)
{
    if (preview == m_preview) {
        return;
    }
    // Keys differ between hidden and the other modes; start over.
    clearAll();
    m_preview = preview;
}

Settings::Preview Notifier::preview() const
{
    return m_preview;
}

void Notifier::setActiveThread(const QString &thread)
{
    m_activeThread = thread;
    if (!thread.isEmpty()) {
        clearThread(thread);
    }
}

void Notifier::setInlineReply(bool enabled)
{
    // Applies to notifications created from now on.
    m_inlineReply = enabled;
}

bool Notifier::inlineReply() const
{
    return m_inlineReply;
}

void Notifier::setEnabled(bool enabled)
{
    m_enabled = enabled;
    if (!enabled) {
        clearAll();
    }
}

bool Notifier::isEnabled() const
{
    return m_enabled;
}

QStringList Notifier::activeThreads() const
{
    QStringList threads;
    for (auto it = m_notes.cbegin(); it != m_notes.cend(); ++it) {
        if (it->notification) {
            threads.append(it.key());
        }
    }
    threads.sort();
    return threads;
}

QString Notifier::keyFor(const QString &thread) const
{
    return m_preview == Settings::Preview::Hidden ? HiddenKey : thread;
}

QString Notifier::titleFor(const QString &thread, const QString &coreTitle) const
{
    return m_contacts ? m_contacts->threadTitle(thread, coreTitle) : coreTitle;
}

QString Notifier::mentionName(const QString &aci) const
{
    if (m_core && m_core->query(QJsonObject{{u"q"_s, u"account"_s}}).toObject().value(u"aci").toString() == aci) {
        const QJsonObject p = m_core->query(QJsonObject{{u"q"_s, u"profile"_s}}).toObject();
        const QString own = QString(p.value(u"given_name").toString() + u' ' + p.value(u"family_name").toString()).trimmed();
        if (!own.isEmpty()) {
            return own;
        }
    }
    return m_contacts ? m_contacts->displayName(aci, {}) : aci;
}

QString Notifier::senderFor(const QString &author, const QString &coreName) const
{
    return m_contacts ? m_contacts->displayName(author, coreName) : coreName;
}

Notifier::Content Notifier::compose(const QString &threadTitle, bool group, const QList<Entry> &entries, int total, Settings::Preview preview)
{
    Content c;
    total = std::max<int>(total, entries.size());
    // Neither names nor text, whatever the preview shows on the unlocked phone.
    c.publicSummary = i18np("New message", "%1 new messages", total);
    switch (preview) {
    case Settings::Preview::Hidden:
        c.title = u"Sigmo"_s;
        c.text = c.publicSummary;
        return c;
    case Settings::Preview::NameOnly:
        c.title = threadTitle;
        c.text = c.publicSummary;
        c.showAvatar = true;
        c.allowReply = true;
        return c;
    case Settings::Preview::Full:
        break;
    }
    c.title = total > 1 ? i18nc("chat name and number of new messages", "%1 (%2)", threadTitle, total) : threadTitle;
    QStringList lines;
    const int first = std::max<int>(0, entries.size() - MaxLines);
    for (int i = first; i < entries.size(); ++i) {
        const Entry &e = entries[i];
        lines.append(group && !e.sender.isEmpty() ? i18nc("sender: message in a group notification", "%1: %2", e.sender, e.body) : e.body);
    }
    c.text = lines.join(u'\n');
    c.showAvatar = true;
    c.allowReply = true;
    return c;
}

void Notifier::handleCoreEvent(const QString &type, const QJsonObject &payload)
{
    if (type == "notify"_L1) {
        show(payload);
    } else if (type == "notify_clear"_L1) {
        clearThread(payload.value("thread"_L1).toString());
    } else if (type == "call_state"_L1) {
        showCall(payload);
    } else if (type == "account_state"_L1 && payload.value("state"_L1).toString() == "unregistered"_L1) {
        signedOut();
    } else if (type == "result"_L1 && !m_replies.isEmpty()) {
        const QString thread = m_replies.take(payload.value(u"id").toInteger());
        if (!thread.isEmpty() && !payload.value(u"ok").toBool()) {
            qCWarning(lcNotify) << "inline reply not sent:" << payload.value(u"error").toString();
            showFailure(i18nc("@title notification", "Reply not sent"), i18n("Open the chat to try again."), thread);
        }
    }
}

void Notifier::show(const QJsonObject &notify)
{
    const QString thread = notify.value("thread"_L1).toString();
    if (!m_enabled || thread.isEmpty() || thread == m_activeThread) {
        return;
    }
    if (notify.value("kind"_L1).toString() == "group_call"_L1) {
        showGroupCall(thread, senderFor(notify.value("author"_L1).toString(), notify.value("sender_name"_L1).toString()));
        return;
    }
    const QString key = keyFor(thread);
    // A closed notification (by the user or the server) has left m_notes: a fresh summary starts.
    Note &note = m_notes[key];
    note.title = titleFor(thread, notify.value("title"_L1).toString());
    note.avatar = notify.value("avatar"_L1).toString();
    note.group = thread.startsWith("g:"_L1);
    Chat &chat = note.chats[thread];
    chat.lastMessageId = notify.value("message_id"_L1).toInteger();
    ++chat.count;
    note.lastThread = thread;
    // The shared notification of the hidden preview shows no lines, and its count follows the chats alone (a chat
    // read elsewhere leaves it).
    if (key != HiddenKey) {
        const QString text = MessageText::snippet(notify.value("body"_L1).toString(), notify.value("kind"_L1).toString(),
                                                  notify.value("mentions"_L1).toArray().toVariantList(),
                                                  [this](const QString &aci) { return mentionName(aci); });
        note.entries.append({senderFor(notify.value("author"_L1).toString(), notify.value("sender_name"_L1).toString()), text});
        while (note.entries.size() > MaxLines) {
            note.entries.removeFirst();
        }
    }
    qCDebug(lcNotify) << "notification for" << thread << "messages:" << note.total();
    m_due.insert(key);
    if (!m_coalesce.isActive()) {
        m_coalesce.start();
    }
}

void Notifier::present(const QString &key, Note &note, bool alert)
{
    const Content c = compose(note.title, note.group, note.entries, note.total(), m_preview);
    if (alert && note.notification) {
        // A new message gets a new notification: Plasma shows no popup for a replaced notification whose popup has
        // closed, and restarts its expiry timer on every replacement (see below).
        closeReliably(std::exchange(note.notification, nullptr));
    }
    const bool fresh = !note.notification;
    KNotification *n = note.notification;
    if (fresh) {
        n = createResident(u"message"_s, this);
        n->setHint(u"category"_s, u"im.received"_s);
        if (key != HiddenKey) {
            // For displays that lead from the notification into the chat (a car).
            n->setHint(u"x-kde-conversation-id"_s, key);
        }
        note.notification = n;

        KNotificationAction *open = n->addDefaultAction(i18nc("@action open the chat", "Open"));
        connect(open, &KNotificationAction::activated, this, [this, key, n] {
            const QString thread = m_notes.value(key).lastThread;
            const QString token = n->xdgActivationToken();
            qCDebug(lcNotify) << "notification clicked";
            Q_EMIT openThread(key == HiddenKey ? QString() : thread, token);
            n->close();
        });
        KNotificationAction *read = n->addAction(i18nc("@action mark the chat as read", "Mark as Read"));
        connect(read, &KNotificationAction::activated, this, [this, key] {
            markRead(key);
        });
        if (c.allowReply && m_inlineReply) {
            auto replyAction = std::make_unique<KNotificationReplyAction>(i18nc("@action reply to a message", "Reply"));
            replyAction->setPlaceholderText(i18nc("@info:placeholder", "Write a reply…"));
            replyAction->setFallbackBehavior(KNotificationReplyAction::FallbackBehavior::UseRegularAction);
            connect(replyAction.get(), &KNotificationReplyAction::replied, this, [this, key](const QString &text) {
                reply(key, text);
            });
            connect(replyAction.get(), &KNotificationReplyAction::activated, this, [this, key, n] {
                // Server without inline reply: open the chat instead.
                Q_EMIT replyRequested(m_notes.value(key).lastThread, n->xdgActivationToken());
                n->close();
            });
            n->setReplyAction(std::move(replyAction));
        } else if (c.allowReply) {
            KNotificationAction *replyAction = n->addAction(i18nc("@action reply to a message", "Reply"));
            connect(replyAction, &KNotificationAction::activated, this, [this, key, n] {
                Q_EMIT replyRequested(m_notes.value(key).lastThread, n->xdgActivationToken());
                n->close();
            });
        }
        connect(n, &KNotification::closed, this, [this, key, n] {
            auto it = m_notes.find(key);
            if (it != m_notes.end() && it->notification == n) {
                m_notes.erase(it);
            }
        });
    }
    n->setTitle(c.title);
    n->setText(c.text);
    n->setHint(PublicSummaryHint, c.publicSummary);
    if (c.showAvatar && !note.avatar.isEmpty() && QFileInfo::exists(note.avatar)) {
        n->setPixmap(QPixmap(note.avatar));
    } else {
        n->setPixmap(QPixmap());
        n->setIconName(u"org.sigmo.Sigmo"_s);
    }
    if (fresh) {
        n->sendEvent();
    } else {
        // A silent change (a counted chat was read elsewhere), which the shell must not announce again. Plasma expires a replaced notification about three
        // minutes later unless it has no timeout; its popup has closed by then, so no popup stays on screen.
        n->setFlags(KNotification::Persistent);
        n->setHint(u"x-kde-silent-update"_s, true);
    }
    // An existing notification updates itself after the setters.
}

void Notifier::setCaller(KNotification *n, const QString &thread)
{
    const bool hidden = m_preview == Settings::Preview::Hidden;
    const QJsonObject t = m_core && !hidden ? m_core->query(QJsonObject{{u"q"_s, u"thread"_s}, {u"thread"_s, thread}}).toObject() : QJsonObject();
    n->setText(hidden ? QString() : titleFor(thread, t.value("title"_L1).toString()));
    const QString aci = thread.startsWith("c:"_L1) ? thread.mid(2) : QString();
    const QString avatar = m_contacts && !aci.isEmpty() ? m_contacts->avatar(aci, t.value("avatar"_L1).toString()) : t.value("avatar"_L1).toString();
    if (!hidden && !avatar.isEmpty() && QFileInfo::exists(avatar))
        n->setPixmap(QPixmap(avatar));
    else
        n->setIconName(u"org.sigmo.Sigmo"_s);
}

void Notifier::showCall(const QJsonObject &call)
{
    const QString callId = call.value("call_id"_L1).toString();
    const QString thread = call.value("thread"_L1).toString();
    const QString state = call.value("state"_L1).toString();
    const bool video = call.value("video"_L1).toBool();
    if (state == "incoming"_L1) {
        const QString ringer = call.value("ringer"_L1).toString();
        ring(callId, thread, video, ringer.isEmpty() ? QString() : senderFor(ringer, {}));
        return;
    }
    if (callId == m_ringCallId)
        stopRinging();
    // Rang here and nobody answered: the caller gave up, nobody took it, or it was over before it could ring.
    const QString reason = call.value("reason"_L1).toString();
    if (state == "ended"_L1 && call.value("direction"_L1).toString() == "incoming"_L1 && call.value("connected_at"_L1).toInteger() == 0
        && (reason == "missed"_L1 || reason == "hangup_remote"_L1 || reason == "too_old"_L1)) {
        showMissedCall(thread, video);
    }
}

void Notifier::ring(const QString &callId, const QString &thread, bool video, const QString &ringer)
{
    // Rings once per call: also not again after the notification was swiped away (a group call reports every
    // change of who is in it as "incoming" again).
    if (!callId.isEmpty() && callId == m_ringCallId)
        return;
    stopRinging();
    m_ringCallId = callId;
    // No timeout: it rings until the call stops ringing; resident keeps it usable once its popup is gone.
    auto *n = new KNotification(RingEvent, KNotification::Persistent | KNotification::LoopSound, this);
    n->setComponentName(ComponentName);
    n->setHint(u"resident"_s, true);
    n->setHint(u"category"_s, u"call.incoming"_s);
    n->setUrgency(KNotification::CriticalUrgency);
    if (thread.startsWith("g:"_L1)) {
        // The group as caller; who lets it ring, as far as the preview shows names.
        const QString unnamed = i18nc("@title notification", "Incoming group call");
        n->setHint(PublicSummaryHint, unnamed);
        n->setTitle(ringer.isEmpty() || m_preview == Settings::Preview::Hidden
                        ? unnamed
                        : i18nc("@title notification, %1 is a name", "%1 is calling the group", ringer));
    } else {
        const QString title = video ? i18nc("@title notification", "Incoming video call") : i18nc("@title notification", "Incoming call");
        n->setHint(PublicSummaryHint, title);
        n->setTitle(title);
    }
    setCaller(n, thread);
    KNotificationAction *open = n->addDefaultAction(i18nc("@action show the call", "Show"));
    connect(open, &KNotificationAction::activated, this, [this, n] {
        Q_EMIT openCallRequested(n->xdgActivationToken());
    });
    KNotificationAction *accept = n->addAction(i18nc("@action take the call", "Accept"));
    connect(accept, &KNotificationAction::activated, this, [this, n, callId, video] {
        Q_EMIT acceptCallRequested(callId, video, n->xdgActivationToken());
    });
    KNotificationAction *decline = n->addAction(i18nc("@action turn the call down", "Decline"));
    connect(decline, &KNotificationAction::activated, this, [this, callId] {
        Q_EMIT declineCallRequested(callId);
    });
    m_ring = n;
    qCInfo(lcNotify) << "ringing, video:" << video;
    n->sendEvent();
}

void Notifier::stopRinging()
{
    m_ringCallId.clear();
    if (m_ring) {
        qCInfo(lcNotify) << "ringing stopped";
        closeReliably(std::exchange(m_ring, nullptr));
    }
}

void Notifier::showMissedCall(const QString &thread, bool video)
{
    // Like a message (Signal): not while message notifications are off or the chat is on screen.
    if (!m_enabled || thread.isEmpty() || thread == m_activeThread)
        return;
    const QString title = thread.startsWith("g:"_L1) ? i18nc("@title notification", "Missed group call")
        : video                                     ? i18nc("@title notification", "Missed video call")
                                                    : i18nc("@title notification", "Missed call");
    showCallNote(u"callMissed"_s, thread, title, title, i18nc("@action call the person back", "Call back"), video);
    qCInfo(lcNotify) << "missed call notification shown, video:" << video;
}

void Notifier::showGroupCall(const QString &thread, const QString &starter)
{
    const QString unnamed = i18nc("@title notification", "A group call started");
    const QString title = starter.isEmpty() || m_preview == Settings::Preview::Hidden
        ? unnamed
        : i18nc("@title notification, %1 is a name", "%1 started a group call", starter);
    showCallNote(GroupCallEvent, thread, title, unnamed, i18nc("@action join the group call", "Join"), false);
    qCInfo(lcNotify) << "group call notification shown";
}

void Notifier::showCallNote(const QString &event, const QString &thread, const QString &title, const QString &publicSummary,
                            const QString &callText, bool video)
{
    if (auto old = m_callNotes.take(thread))
        closeReliably(old);
    auto *n = createResident(event, this);
    n->setTitle(title);
    n->setHint(PublicSummaryHint, publicSummary);
    setCaller(n, thread);
    KNotificationAction *open = n->addDefaultAction(i18nc("@action open the chat", "Open"));
    connect(open, &KNotificationAction::activated, this, [this, thread, n] {
        Q_EMIT openThread(thread, n->xdgActivationToken());
        n->close();
    });
    KNotificationAction *call = n->addAction(callText);
    connect(call, &KNotificationAction::activated, this, [this, thread, video, n] {
        Q_EMIT callBackRequested(thread, video, n->xdgActivationToken());
        n->close();
    });
    connect(n, &KNotification::closed, this, [this, thread, n] {
        if (m_callNotes.value(thread) == n)
            m_callNotes.remove(thread);
    });
    m_callNotes.insert(thread, n);
    n->sendEvent();
}

void Notifier::showProblem(const QString &title, const QString &text)
{
    KNotification *n = m_problem;
    const bool fresh = !n;
    if (fresh) {
        n = new KNotification(ErrorEvent, KNotification::Persistent, this);
        n->setComponentName(ComponentName);
        n->setUrgency(KNotification::HighUrgency);
        n->setHint(PublicSummaryHint, needsAttention());
        n->setIconName(u"org.sigmo.Sigmo"_s);
        KNotificationAction *open = n->addDefaultAction(i18nc("@action open the app", "Open"));
        connect(open, &KNotificationAction::activated, this, [this, n] {
            // It closes now: a problem reported from here on needs a new one.
            if (m_problem == n) {
                m_problem = nullptr;
            }
            Q_EMIT problemActivated(n->xdgActivationToken());
            n->close();
        });
        m_problem = n;
    }
    qCInfo(lcNotify) << "problem notification shown";
    n->setTitle(title);
    n->setText(text);
    if (fresh) {
        n->sendEvent();
    }
}

void Notifier::clearProblem()
{
    if (m_problem) {
        closeReliably(std::exchange(m_problem, nullptr));
    }
}

void Notifier::reply(const QString &key, const QString &text)
{
    const QString thread = m_notes.value(key).lastThread;
    if (thread.isEmpty() || text.trimmed().isEmpty()) {
        return;
    }
    if (m_core) {
        const qint64 id = m_core->command(QJsonObject{
            {u"cmd"_s, u"send"_s},
            {u"thread"_s, thread},
            {u"body"_s, text},
            {u"local_id"_s, QUuid::createUuid().toString(QUuid::WithoutBraces)},
        });
        m_replies.insert(id, thread);
    }
    qCDebug(lcNotify) << "inline reply to" << thread;
    // Answering implies having read the chat.
    markRead(key);
}

void Notifier::showFailure(const QString &title, const QString &text, const QString &thread)
{
    auto *n = createResident(ErrorEvent, this);
    n->setHint(PublicSummaryHint, needsAttention());
    n->setIconName(u"org.sigmo.Sigmo"_s);
    n->setTitle(title);
    n->setText(text);
    KNotificationAction *open = n->addDefaultAction(i18nc("@action open the chat", "Open"));
    connect(open, &KNotificationAction::activated, this, [this, thread, n] {
        if (thread.isEmpty()) {
            Q_EMIT problemActivated(n->xdgActivationToken());
        } else {
            Q_EMIT openThread(thread, n->xdgActivationToken());
        }
        n->close();
    });
    n->sendEvent();
}

void Notifier::markRead(const QString &key)
{
    auto it = m_notes.find(key);
    if (it == m_notes.end()) {
        return;
    }
    const QHash<QString, Chat> chats = it->chats;
    for (auto c = chats.cbegin(); c != chats.cend(); ++c) {
        if (!m_core) {
            break;
        }
        // Read receipts refer to the timestamp of the newest message; without it everything up to now is read.
        qint64 upTo = 0;
        if (c->lastMessageId > 0) {
            const QJsonValue msg = m_core->query(QJsonObject{{u"q"_s, u"message"_s}, {u"id"_s, c->lastMessageId}});
            upTo = msg.toObject().value("ts"_L1).toInteger();
        }
        if (upTo <= 0) {
            upTo = QDateTime::currentMSecsSinceEpoch();
        }
        m_core->command(QJsonObject{{u"cmd"_s, u"mark_read"_s}, {u"thread"_s, c.key()}, {u"up_to_ts"_s, upTo}});
    }
    qCDebug(lcNotify) << "marked read from notification:" << chats.size() << "chat(s)";
    QPointer<KNotification> n = it->notification;
    m_notes.erase(it);
    if (n) {
        closeReliably(n);
    }
}

void Notifier::clearThread(const QString &thread)
{
    if (auto note = m_callNotes.take(thread))
        closeReliably(note);
    const QString key = keyFor(thread);
    auto it = m_notes.find(key);
    if (it == m_notes.end() || !it->chats.contains(thread)) {
        return;
    }
    qCDebug(lcNotify) << "notification withdrawn for" << thread;
    if (it->chats.size() > 1) {
        // Hidden preview: the other chats keep their part of the shared notification.
        it->chats.remove(thread);
        if (it->lastThread == thread) {
            it->lastThread = it->chats.cbegin().key();
        }
        if (it->notification) {
            present(key, *it, false);
        }
        return;
    }
    QPointer<KNotification> n = it->notification;
    m_notes.erase(it);
    if (n) {
        closeReliably(n);
    }
}

void Notifier::signedOut()
{
    m_replies.clear();
    clearAll();
    // Failures of messages that are gone with their chats.
    const auto open = findChildren<KNotification *>(Qt::FindDirectChildrenOnly);
    for (KNotification *n : open) {
        if (n->eventId() == ErrorEvent && n != m_problem) {
            closeReliably(n);
        }
    }
}

void Notifier::clearAll()
{
    for (const auto &note : std::exchange(m_callNotes, {})) {
        if (note)
            closeReliably(note);
    }
    const auto notes = std::exchange(m_notes, {});
    for (const Note &note : notes) {
        if (note.notification) {
            closeReliably(note.notification);
        }
    }
}

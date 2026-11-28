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
}

Notifier::~Notifier()
{
    // Notifications stay on screen without us, but their actions would be dead.
    clearAll();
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

QString Notifier::senderFor(const QString &thread, const QString &coreName) const
{
    if (!m_contacts) {
        return coreName;
    }
    // The author is not in the payload; the thread's last author is the sender of this message.
    QString aci;
    if (thread.startsWith("g:"_L1) && m_core) {
        aci = m_core->query(QJsonObject{{u"q"_s, u"thread"_s}, {u"thread"_s, thread}}).toObject().value(u"last_author_aci").toString();
    } else if (thread.startsWith("c:"_L1)) {
        aci = thread.mid(2);
    }
    return m_contacts->displayName(aci, coreName);
}

Notifier::Content Notifier::compose(const QString &threadTitle, bool group, const QList<Entry> &entries, int total, Settings::Preview preview)
{
    Content c;
    total = std::max<int>(total, entries.size());
    switch (preview) {
    case Settings::Preview::Hidden:
        c.title = u"Sigmo"_s;
        c.text = i18np("New message", "%1 new messages", total);
        return c;
    case Settings::Preview::NameOnly:
        c.title = threadTitle;
        c.text = i18np("New message", "%1 new messages", total);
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
    } else if (type == "call_incoming"_L1) {
        showCall(payload.value("thread"_L1).toString(), payload.value("video"_L1).toBool());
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
    const QString key = keyFor(thread);
    Note &note = m_notes[key];
    if (!note.notification) {
        // The previous notification was closed (by the user or the server): start a fresh summary.
        note = Note{};
    }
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
        note.entries.append({senderFor(thread, notify.value("sender_name"_L1).toString()), text});
        while (note.entries.size() > MaxLines) {
            note.entries.removeFirst();
        }
    }
    qCDebug(lcNotify) << "notification for" << thread << "messages:" << note.total();
    present(key, note);
}

void Notifier::present(const QString &key, Note &note)
{
    const Content c = compose(note.title, note.group, note.entries, note.total(), m_preview);
    const bool fresh = !note.notification;
    KNotification *n = note.notification;
    if (fresh) {
        n = new KNotification(u"message"_s, KNotification::CloseOnTimeout, this);
        n->setComponentName(ComponentName);
        n->setHint(u"category"_s, u"im.received"_s);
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
    if (c.showAvatar && !note.avatar.isEmpty() && QFileInfo::exists(note.avatar)) {
        n->setPixmap(QPixmap(note.avatar));
    } else {
        n->setPixmap(QPixmap());
        n->setIconName(u"org.sigmo.Sigmo"_s);
    }
    if (fresh) {
        n->sendEvent();
    }
    // An existing notification updates itself after the setters.
}

void Notifier::showCall(const QString &thread, bool video)
{
    if (!m_enabled || thread.isEmpty() || thread == m_activeThread) {
        return;
    }
    auto *n = new KNotification(u"call"_s, KNotification::CloseOnTimeout, this);
    n->setComponentName(ComponentName);
    n->setIconName(u"org.sigmo.Sigmo"_s);
    n->setHint(u"category"_s, u"call.incoming"_s);
    const QString title = video ? i18nc("@title notification", "Incoming video call") : i18nc("@title notification", "Incoming call");
    const QString caller = m_preview == Settings::Preview::Hidden ? QString() : titleFor(thread, {});
    n->setTitle(caller.isEmpty() ? title : i18nc("@title notification: kind of call, caller", "%1 from %2", title, caller));
    n->setText(i18n("Sigmo cannot take calls yet. Answer on your phone or another device."));
    KNotificationAction *open = n->addDefaultAction(i18nc("@action open the chat", "Open"));
    connect(open, &KNotificationAction::activated, this, [this, thread, n] {
        Q_EMIT openThread(thread, n->xdgActivationToken());
        n->close();
    });
    qCInfo(lcNotify) << "call notification shown, video:" << video;
    n->sendEvent();
}

void Notifier::showProblem(const QString &title, const QString &text)
{
    KNotification *n = m_problem;
    const bool fresh = !n;
    if (fresh) {
        n = new KNotification(u"error"_s, KNotification::Persistent, this);
        n->setComponentName(ComponentName);
        n->setUrgency(KNotification::HighUrgency);
        n->setIconName(u"org.sigmo.Sigmo"_s);
        KNotificationAction *open = n->addDefaultAction(i18nc("@action open the app", "Open"));
        connect(open, &KNotificationAction::activated, this, [this, n] {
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
        m_problem->close();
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
    auto *n = new KNotification(u"error"_s, KNotification::CloseOnTimeout, this);
    n->setComponentName(ComponentName);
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
        n->close();
    }
}

void Notifier::clearThread(const QString &thread)
{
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
            present(key, *it);
        }
        return;
    }
    QPointer<KNotification> n = it->notification;
    m_notes.erase(it);
    if (n) {
        n->close();
    }
}

void Notifier::clearAll()
{
    const auto notes = std::exchange(m_notes, {});
    for (const Note &note : notes) {
        if (note.notification) {
            note.notification->close();
        }
    }
}

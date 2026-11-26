// SPDX-License-Identifier: AGPL-3.0-or-later
#include "Notifier.h"

#include "AddressBook.h"
#include "bridge/CoreBackend.h"

#include <KLocalizedString>
#include <KNotification>
#include <KNotificationReplyAction>
#include <QDateTime>
#include <QFileInfo>
#include <QJsonValue>
#include <QLoggingCategory>
#include <QJsonArray>
#include <QPixmap>
#include <QRegularExpression>
#include <QUuid>

Q_LOGGING_CATEGORY(lcNotify, "sigmo.platform.notify")

using namespace Qt::StringLiterals;

namespace
{
// In hidden preview mode all chats share one notification.
const QString HiddenKey = u"*"_s;
}

Notifier::Notifier(CoreBackend *core, QObject *parent)
    : QObject(parent)
    , m_core(core)
    , m_componentName(u"sigmo"_s)
{
    if (m_core) {
        connect(m_core, &CoreBackend::event, this, &Notifier::handleCoreEvent);
    }
}

void Notifier::setAddressBook(AddressBook *book)
{
    m_addressBook = book;
}

QString Notifier::bodyText(const QString &body)
{
    static const QRegularExpression mime(u"^(application|audio|font|image|message|model|multipart|text|video)/[A-Za-z0-9.+_-]+$"_s);
    if (body.size() >= 128 || !mime.match(body).hasMatch()) {
        return body;
    }
    const QString type = body.section(u'/', 0, 0);
    if (body == "image/webp"_L1) {
        return i18nc("notification, message is a sticker", "Sticker");
    }
    if (body == "image/gif"_L1) {
        return i18nc("notification, message is an animation", "GIF");
    }
    if (type == "image"_L1) {
        return i18nc("notification, message is a picture", "📷 Photo");
    }
    if (type == "video"_L1) {
        return i18nc("notification, message is a video", "🎥 Video");
    }
    if (body == "audio/aac"_L1) {
        return i18nc("notification, message is a voice message", "🎤 Voice message");
    }
    if (type == "audio"_L1) {
        return i18nc("notification, message is an audio file", "🎵 Audio");
    }
    return i18nc("notification, message is a file", "📎 File");
}

QString Notifier::nameText(const QString &name)
{
    static const QRegularExpression uuid(u"^(PNI:)?[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"_s);
    return uuid.match(name).hasMatch() ? i18nc("contact without name or number", "Unknown") : name;
}

QString Notifier::phoneBookName(const QString &aci) const
{
    if (aci.isEmpty() || !m_addressBook || !m_addressBook->isEnabled() || !m_core) {
        return {};
    }
    const QJsonArray contacts = m_core->query(QJsonObject{{u"q"_s, u"contacts"_s}}).toArray();
    for (const QJsonValue &v : contacts) {
        const QJsonObject c = v.toObject();
        if (c.value("aci"_L1).toString() == aci) {
            return m_addressBook->nameFor(c.value("number"_L1).toString());
        }
    }
    return {};
}

Notifier::~Notifier()
{
    // Notifications stay on screen without us, but their actions would be dead.
    clearAll();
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

void Notifier::setComponentName(const QString &name)
{
    m_componentName = name;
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

void Notifier::setEnabled(bool enabled)
{
    m_enabled = enabled;
}

bool Notifier::isEnabled() const
{
    return m_enabled;
}

void Notifier::handleCoreEvent(const QString &type, const QJsonObject &payload)
{
    if (type == "notify"_L1) {
        show(payload);
    } else if (type == "notify_clear"_L1) {
        clearThread(payload.value("thread"_L1).toString());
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
    note.title = nameText(notify.value("title"_L1).toString());
    if (thread.startsWith("c:"_L1)) {
        if (const QString book = phoneBookName(thread.mid(2)); !book.isEmpty()) {
            note.title = book;
        }
    }
    note.avatar = notify.value("avatar"_L1).toString();
    note.group = thread.startsWith("g:"_L1);
    note.lastMessageId = notify.value("message_id"_L1).toInteger();
    QString sender = nameText(notify.value("sender_name"_L1).toString());
    if (note.group && m_addressBook && m_addressBook->isEnabled()) {
        // The author is not in the payload; the thread's last author is the sender of this message.
        const QJsonObject t = m_core ? m_core->query(QJsonObject{{u"q"_s, u"thread"_s}, {u"thread"_s, thread}}).toObject() : QJsonObject();
        if (const QString book = phoneBookName(t.value("last_author_aci"_L1).toString()); !book.isEmpty()) {
            sender = book;
        }
    }
    note.entries.append({sender, bodyText(notify.value("body"_L1).toString())});
    while (note.entries.size() > MaxLines) {
        note.entries.removeFirst();
    }
    ++note.total;
    // Actions act on this chat; in hidden mode the last one wins.
    note.thread = thread;
    present(key, note);
}

void Notifier::present(const QString &key, Note &note)
{
    const Content c = compose(note.title, note.group, note.entries, note.total, m_preview);
    const bool fresh = !note.notification;
    KNotification *n = note.notification;
    if (fresh) {
        n = new KNotification(u"message"_s, KNotification::CloseOnTimeout, this);
        n->setComponentName(m_componentName);
        n->setHint(u"category"_s, u"im.received"_s);
        note.notification = n;

        KNotificationAction *open = n->addDefaultAction(i18nc("@action open the chat", "Open"));
        connect(open, &KNotificationAction::activated, this, [this, key, n] {
            const QString thread = m_notes.value(key).thread;
            const QString token = n->xdgActivationToken();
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
                Q_EMIT replyRequested(m_notes.value(key).thread, n->xdgActivationToken());
                n->close();
            });
            n->setReplyAction(std::move(replyAction));
        } else if (c.allowReply) {
            KNotificationAction *replyAction = n->addAction(i18nc("@action reply to a message", "Reply"));
            connect(replyAction, &KNotificationAction::activated, this, [this, key, n] {
                Q_EMIT replyRequested(m_notes.value(key).thread, n->xdgActivationToken());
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

void Notifier::showProblem(const QString &title, const QString &text)
{
    KNotification *n = m_problem;
    const bool fresh = !n;
    if (fresh) {
        n = new KNotification(u"error"_s, KNotification::Persistent, this);
        n->setComponentName(m_componentName);
        n->setUrgency(KNotification::HighUrgency);
        n->setIconName(u"org.sigmo.Sigmo"_s);
        KNotificationAction *open = n->addDefaultAction(i18nc("@action open the app", "Open"));
        connect(open, &KNotificationAction::activated, this, [this, n] {
            Q_EMIT problemActivated(n->xdgActivationToken());
            n->close();
        });
        m_problem = n;
    }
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
    const QString thread = m_notes.value(key).thread;
    if (thread.isEmpty() || text.trimmed().isEmpty()) {
        return;
    }
    if (m_core) {
        m_core->command(QJsonObject{
            {u"cmd"_s, u"send"_s},
            {u"thread"_s, thread},
            {u"body"_s, text},
            {u"local_id"_s, QUuid::createUuid().toString(QUuid::WithoutBraces)},
        });
    }
    Q_EMIT replied(thread, text);
    // Answering implies having read the chat.
    markRead(key);
}

void Notifier::markRead(const QString &key)
{
    const QString thread = m_notes.value(key).thread;
    auto it = m_notes.find(key);
    if (thread.isEmpty() || it == m_notes.end()) {
        return;
    }
    const qint64 messageId = it->lastMessageId;
    if (m_core) {
        // Read receipts refer to the timestamp of the newest message; without it everything up to now is read.
        qint64 upTo = 0;
        if (messageId > 0) {
            const QJsonValue msg = m_core->query(QJsonObject{{u"q"_s, u"message"_s}, {u"id"_s, messageId}});
            upTo = msg.toObject().value("ts"_L1).toInteger();
        }
        if (upTo <= 0) {
            upTo = QDateTime::currentMSecsSinceEpoch();
        }
        m_core->command(QJsonObject{{u"cmd"_s, u"mark_read"_s}, {u"thread"_s, thread}, {u"up_to_ts"_s, upTo}});
    }
    Q_EMIT markedRead(thread);
    clearThread(thread);
}

void Notifier::clearThread(const QString &thread)
{
    // In hidden mode the shared notification belongs to the last chat that notified.
    QString key = thread;
    if (m_preview == Settings::Preview::Hidden) {
        if (m_notes.value(HiddenKey).thread != thread) {
            return;
        }
        key = HiddenKey;
    }
    auto it = m_notes.find(key);
    if (it == m_notes.end()) {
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

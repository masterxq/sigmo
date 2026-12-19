// SPDX-License-Identifier: AGPL-3.0-or-later
#include "CarDisplay.h"

#include "ContactDirectory.h"
#include "MessageText.h"
#include "bridge/CoreBackend.h"

#include <KLocalizedString>

#include <QDateTime>
#include <QFileInfo>
#include <QJsonArray>
#include <QUuid>

using namespace Qt::StringLiterals;
using namespace Linauto;

namespace
{
const QString BusName = u"org.sigmo.Sigmo.Car"_s;
const QString ChatPrefix = u"/chat/"_s;
// Messages of a chat shown in the car, the newest ones.
constexpr int CarMessages = 30;

QString pathOf(const QString &thread)
{
    return ChatPrefix + thread;
}

// A chat picture for the car: only files that exist are named.
void addAvatar(auto &target, const QString &file)
{
    if (!file.isEmpty() && QFileInfo::exists(file)) {
        target.image(Image::file(file, u"avatar"_s));
    }
}
}

CarDisplay::CarDisplay(CoreBackend *core, ContactDirectory *contacts, QObject *parent)
    : CarAppService(parent)
    , m_core(core)
    , m_contacts(contacts)
{
    setFeatures({u"conversations"_s});
    connect(m_core, &CoreBackend::event, this, &CarDisplay::onCoreEvent);
}

bool CarDisplay::start()
{
    return registerService(BusName);
}

void CarDisplay::onCoreEvent(const QString &type, const QJsonObject &payload)
{
    if (!hostConnected()) {
        return;
    }
    if (type == "message_new"_L1 || type == "message_updated"_L1) {
        invalidate({u"/"_s, pathOf(payload.value("message"_L1).toObject().value("thread"_L1).toString())});
    } else if (type == "message_removed"_L1 || type == "thread_removed"_L1) {
        invalidate({u"/"_s, pathOf(payload.value("thread"_L1).toString())});
    } else if (type == "thread_updated"_L1) {
        invalidate({u"/"_s, pathOf(payload.value("thread"_L1).toObject().value("id"_L1).toString())});
    } else if (type == "contacts_changed"_L1 || type == "account_state"_L1) {
        invalidate();
    }
}

QString CarDisplay::titleOf(const QJsonObject &thread) const
{
    return m_contacts->threadTitle(thread.value("id"_L1).toString(), thread.value("title"_L1).toString());
}

QString CarDisplay::mentionName(const QString &aci) const
{
    return m_contacts->displayName(aci);
}

QJsonObject CarDisplay::threadOf(const QString &path) const
{
    if (!path.startsWith(ChatPrefix) || path.size() == ChatPrefix.size()) {
        return {};
    }
    return m_core->query(QJsonObject{{u"q"_s, u"thread"_s}, {u"thread"_s, path.mid(ChatPrefix.size())}}).toObject();
}

QVariantMap CarDisplay::screen(const QString &path, const QVariantMap &)
{
    if (path == "/"_L1) {
        return chatList();
    }
    const QJsonObject thread = threadOf(path);
    if (!thread.isEmpty()) {
        return chat(thread);
    }
    fail(Error::NotFound, i18n("Not available"));
    return {};
}

QVariantMap CarDisplay::chatList()
{
    ListTemplate list(i18nc("@title list of chats on a car display", "Chats"));
    list.empty(i18nc("@info", "No chats"));
    const auto nameOf = [this](const QString &aci) {
        return mentionName(aci);
    };
    const QJsonArray threads = m_core->query(QJsonObject{{u"q"_s, u"threads"_s}, {u"archived"_s, false}}).toArray();
    for (const QJsonValue &value : threads) {
        const QJsonObject thread = value.toObject();
        const QString id = thread.value("id"_L1).toString();
        if (id.isEmpty() || thread.value("blocked"_L1).toBool()) {
            continue;
        }
        const QString title = titleOf(thread);
        const QString kind = thread.value("last_kind"_L1).toString();
        QString text = kind == "call"_L1 ? i18nc("@info the last entry of a chat is a call", "Call")
                                         : MessageText::snippet(thread.value("last_snippet"_L1).toString(), kind,
                                                                thread.value("last_mentions"_L1).toArray().toVariantList(), nameOf);
        const QString author = thread.value("last_author"_L1).toString();
        if (thread.value("kind"_L1).toString() == "group"_L1 && !author.isEmpty() && !text.isEmpty()) {
            text = i18nc("@info a message in a group: %1 its author, %2 its text", "%1: %2",
                         m_contacts->displayName(thread.value("last_author_aci"_L1).toString(), author), text);
        }
        const int unread = thread.value("unread"_L1).toInt();
        const QString path = pathOf(id);
        Row row(id, title);
        row.text(text).push(path).preview(path).privacy({title, unread > 0 ? i18np("%1 new message", "%1 new messages", unread) : QString(), false});
        if (const qint64 ts = thread.value("last_ts"_L1).toInteger(); ts > 0) {
            row.time(QDateTime::fromMSecsSinceEpoch(ts));
        }
        if (unread > 0) {
            row.count(unread);
        }
        addAvatar(row, id.startsWith("c:"_L1) ? m_contacts->avatar(id.mid(2), thread.value("avatar"_L1).toString())
                                              : thread.value("avatar"_L1).toString());
        list.add(row);
    }
    return list;
}

QVariantMap CarDisplay::chat(const QJsonObject &thread)
{
    const QString id = thread.value("id"_L1).toString();
    const QString title = titleOf(thread);
    const bool group = thread.value("kind"_L1).toString() == "group"_L1;
    const int unread = thread.value("unread"_L1).toInt();
    ConversationTemplate conversation(id, title);
    conversation.group(group).unread(unread).privacy({title, QString(), false});
    addAvatar(conversation, id.startsWith("c:"_L1) ? m_contacts->avatar(id.mid(2), thread.value("avatar"_L1).toString())
                                                   : thread.value("avatar"_L1).toString());

    const auto nameOf = [this](const QString &aci) {
        return mentionName(aci);
    };
    // The newest last.
    const QJsonArray messages = m_core->query(QJsonObject{{u"q"_s, u"messages"_s}, {u"thread"_s, id}, {u"limit"_s, CarMessages}}).toArray();
    for (const QJsonValue &value : messages) {
        const QJsonObject m = value.toObject();
        const QString kind = m.value("kind"_L1).toString();
        if (kind == "system"_L1 || kind == "story"_L1) {
            continue;
        }
        const bool mine = m.value("outgoing"_L1).toBool();
        QString text;
        if (m.value("deleted"_L1).toBool()) {
            text = i18nc("@info", "This message was deleted");
        } else if (kind == "call"_L1) {
            text = i18nc("@info an entry of a chat is a call", "Call");
        } else {
            text = MessageText::displayText(m.value("body"_L1).toString(), m.value("mentions"_L1).toArray().toVariantList(), {}, nameOf).text;
        }
        const QString sender = mine ? QString() : m_contacts->displayName(m.value("author"_L1).toString(), m.value("author_name"_L1).toString());
        Linauto::Message entry(QString::number(m.value("id"_L1).toInteger()), sender, text, QDateTime::fromMSecsSinceEpoch(m.value("ts"_L1).toInteger()), mine);
        const QJsonArray attachments = m.value("attachments"_L1).toArray();
        if (!attachments.isEmpty() && !m.value("deleted"_L1).toBool()) {
            entry.attachment(MessageText::snippet(attachments.first().toObject().value("mime"_L1).toString()));
        } else if (!m.value("poll"_L1).isNull() && !m.value("poll"_L1).isUndefined()) {
            entry.attachment(i18nc("@info a message is a poll", "Poll"));
        }
        if (m.value("status"_L1).toString() == "failed"_L1) {
            entry.failed();
        }
        conversation.add(entry);
    }

    if (!thread.value("left"_L1).toBool() && !thread.value("blocked"_L1).toBool() && !thread.value("requested"_L1).toBool()) {
        conversation.addAction(Action(u"reply"_s, i18nc("@action:button", "Reply"))
                                   .kind(u"reply"_s)
                                   .icon(u"mail-reply-sender"_s)
                                   .style(u"primary"_s)
                                   .input(u"reply"_s, i18nc("@info prompt for the text of a reply, %1 is a chat", "Message to %1", title)));
    }
    if (unread > 0) {
        conversation.addAction(Action(u"mark-read"_s, i18nc("@action:button mark the chat as read", "Mark as Read")).kind(u"mark-read"_s).icon(u"dialog-ok"_s));
    }
    return conversation;
}

void CarDisplay::markRead(const QString &thread)
{
    // Read receipts refer to the timestamp of the newest message; without one everything up to now is read.
    const QJsonArray last = m_core->query(QJsonObject{{u"q"_s, u"messages"_s}, {u"thread"_s, thread}, {u"limit"_s, 1}}).toArray();
    qint64 upTo = last.isEmpty() ? 0 : last.last().toObject().value("ts"_L1).toInteger();
    if (upTo <= 0) {
        upTo = QDateTime::currentMSecsSinceEpoch();
    }
    m_core->command(QJsonObject{{u"cmd"_s, u"mark_read"_s}, {u"thread"_s, thread}, {u"up_to_ts"_s, upTo}});
}

QVariantMap CarDisplay::activate(const QString &path, const QString &action, const QVariantMap &)
{
    const QJsonObject thread = threadOf(path);
    if (thread.isEmpty() || action != "mark-read"_L1) {
        fail(Error::NotFound, i18n("Not available"));
        return {};
    }
    markRead(thread.value("id"_L1).toString());
    return Result::invalidate({path, u"/"_s});
}

QVariantMap CarDisplay::submitText(const QString &path, const QString &field, const QString &text)
{
    const QJsonObject thread = threadOf(path);
    if (thread.isEmpty() || field != "reply"_L1) {
        fail(Error::NotFound, i18n("Not available"));
        return {};
    }
    if (text.trimmed().isEmpty()) {
        fail(Error::InvalidArgs, i18n("No text"));
        return {};
    }
    const QString id = thread.value("id"_L1).toString();
    m_core->command(QJsonObject{
        {u"cmd"_s, u"send"_s},
        {u"thread"_s, id},
        {u"body"_s, text},
        {u"local_id"_s, QUuid::createUuid().toString(QUuid::WithoutBraces)},
    });
    // Answering implies having read the chat.
    markRead(id);
    return Result::combine({Result::toast(i18nc("@info a message was handed over for sending", "Sent")), Result::invalidate({path, u"/"_s})});
}

QString CarDisplay::resolveConversation(const QString &conversationId)
{
    const QJsonObject thread = m_core->query(QJsonObject{{u"q"_s, u"thread"_s}, {u"thread"_s, conversationId}}).toObject();
    return thread.isEmpty() ? QString() : pathOf(conversationId);
}

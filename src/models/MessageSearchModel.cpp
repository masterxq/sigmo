// SPDX-License-Identifier: AGPL-3.0-or-later
#include "MessageSearchModel.h"

#include "SigmoApi.h"
#include "bridge/CoreBackend.h"

#include <QHash>
#include <QJsonArray>
#include <QJsonObject>

#include <KLocalizedString>

MessageSearchModel::MessageSearchModel(QObject *parent)
    : QAbstractListModel(parent)
{
    m_delay.setSingleShot(true);
    m_delay.setInterval(250);
    connect(&m_delay, &QTimer::timeout, this, &MessageSearchModel::reload);
    if (auto *api = SigmoApi::instance()) {
        // Deleted messages and chats leave the results; names follow the contacts.
        connect(api, &SigmoApi::coreEvent, this, [this](const QString &type, const QJsonObject &) {
            if (!m_rows.isEmpty() && (type == QLatin1String("message_removed") || type == QLatin1String("thread_removed")))
                m_delay.start();
        });
        connect(api, &SigmoApi::contactsChanged, this, [this] {
            if (!m_rows.isEmpty())
                m_delay.start();
        });
    }
}

int MessageSearchModel::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : int(m_rows.size());
}

QVariant MessageSearchModel::data(const QModelIndex &index, int role) const
{
    if (!index.isValid() || index.row() >= m_rows.size())
        return {};
    const auto &r = m_rows.at(index.row());
    switch (role) {
    case MessageIdRole:
        return r.value(QStringLiteral("id"));
    case ThreadIdRole:
        return r.value(QStringLiteral("thread"));
    case KindRole:
        return r.value(QStringLiteral("kind"));
    case TitleRole:
        return r.value(QStringLiteral("title"));
    case AvatarRole:
        return r.value(QStringLiteral("avatar"));
    case AuthorRole:
        return r.value(QStringLiteral("author"));
    case AuthorNameRole:
        return r.value(QStringLiteral("author_name"));
    case TimestampRole:
        return r.value(QStringLiteral("ts"));
    case TimeTextRole:
        return SigmoApi::instance() ? SigmoApi::instance()->formatListTime(r.value(QStringLiteral("ts")).toLongLong()) : QString();
    case SnippetRole:
        return r.value(QStringLiteral("snippet"));
    case UnreadRole:
        return 0;
    case MutedRole:
    case BlockedRole:
    case LeftRole:
        return false;
    case DraftRole:
    case LastStatusRole:
        return QString();
    case TypingRole:
        return QStringList();
    case LastCallRole:
        return QVariant();
    }
    return {};
}

QHash<int, QByteArray> MessageSearchModel::roleNames() const
{
    // Named like the roles of ThreadListModel, so a ThreadDelegate shows a hit.
    return {
        {MessageIdRole, "messageId"}, {ThreadIdRole, "threadId"},   {KindRole, "kind"},
        {TitleRole, "title"},         {AvatarRole, "avatar"},       {AuthorRole, "author"},
        {AuthorNameRole, "lastAuthor"}, {TimestampRole, "ts"},      {TimeTextRole, "timeText"},
        {SnippetRole, "lastSnippet"}, {UnreadRole, "unread"},       {MutedRole, "muted"},
        {DraftRole, "draft"},         {TypingRole, "typing"},       {BlockedRole, "blocked"},
        {LeftRole, "hasLeft"},        {LastStatusRole, "lastStatus"}, {LastCallRole, "lastCall"},
    };
}

void MessageSearchModel::setFilterText(const QString &text)
{
    if (text == m_filter)
        return;
    m_filter = text;
    Q_EMIT filterTextChanged();
    m_delay.start();
}

QString MessageSearchModel::excerpt(const QString &text, const QString &needle)
{
    QString line = text;
    line.replace(QLatin1Char('\n'), QLatin1Char(' '));
    constexpr int Before = 20;
    const qsizetype at = needle.isEmpty() ? -1 : line.indexOf(needle, 0, Qt::CaseInsensitive);
    if (at <= Before + 10)
        return line;
    // Start at the beginning of a word shortly before the hit.
    qsizetype from = at - Before;
    const qsizetype space = line.lastIndexOf(QLatin1Char(' '), from);
    if (space >= 0 && at - space <= Before * 2)
        from = space + 1;
    return QStringLiteral("…") + line.mid(from);
}

void MessageSearchModel::reload()
{
    m_delay.stop();
    beginResetModel();
    m_rows.clear();
    auto *api = SigmoApi::instance();
    const QString needle = m_filter.trimmed();
    if (api && api->core() && needle.size() >= MinLength) {
        const QJsonArray hits = api->core()
                                    ->query({{QStringLiteral("q"), QStringLiteral("search")},
                                             {QStringLiteral("text"), needle},
                                             {QStringLiteral("limit"), Limit}})
                                    .toArray();
        QHash<QString, QVariantMap> threads;
        for (const auto &v : hits) {
            const QJsonObject m = v.toObject();
            const QString threadId = m.value(QStringLiteral("thread")).toString();
            auto t = threads.find(threadId);
            if (t == threads.end())
                t = threads.insert(threadId, api->thread(threadId));
            // The text as shown in the chat (names for mentions); a hit may also be in a caption or file name.
            QString text = api->displayText(m.value(QStringLiteral("body")).toString(), m.value(QStringLiteral("mentions")).toArray().toVariantList())
                               .value(QStringLiteral("text"))
                               .toString();
            if (!text.contains(needle, Qt::CaseInsensitive)) {
                for (const auto &a : m.value(QStringLiteral("attachments")).toArray()) {
                    for (const auto *key : {"caption", "name"}) {
                        const QString s = a.toObject().value(QLatin1String(key)).toString();
                        if (s.contains(needle, Qt::CaseInsensitive)) {
                            text = s;
                            break;
                        }
                    }
                }
            }
            const QString author = m.value(QStringLiteral("author")).toString();
            const QString authorName = m.value(QStringLiteral("outgoing")).toBool()
                ? i18nc("author of the last message in the chat list is the user", "You")
                : api->contactName(author, m.value(QStringLiteral("author_name")).toString());
            m_rows.append(QVariantMap{
                {QStringLiteral("id"), m.value(QStringLiteral("id")).toVariant()},
                {QStringLiteral("thread"), threadId},
                {QStringLiteral("kind"), t->value(QStringLiteral("kind"))},
                {QStringLiteral("title"), t->value(QStringLiteral("title"))},
                {QStringLiteral("avatar"), t->value(QStringLiteral("avatar"))},
                {QStringLiteral("author"), author},
                {QStringLiteral("author_name"), authorName},
                {QStringLiteral("ts"), m.value(QStringLiteral("ts")).toVariant()},
                {QStringLiteral("snippet"), excerpt(text, needle)},
            });
        }
    }
    endResetModel();
    Q_EMIT countChanged();
}

QVariantMap MessageSearchModel::get(int row) const
{
    return row >= 0 && row < m_rows.size() ? m_rows.at(row) : QVariantMap();
}

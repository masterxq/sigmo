// SPDX-License-Identifier: AGPL-3.0-or-later
#include "MessageModel.h"

#include "SigmoApi.h"
#include "bridge/CoreBackend.h"

#include <QDateTime>
#include <QJsonArray>

#include <algorithm>

namespace
{
constexpr qint64 GroupGapMs = 5 * 60 * 1000;
constexpr qint64 EditWindowMs = 24 * 60 * 60 * 1000;
constexpr int MaxSearchPages = 25;

qint64 tsOf(const QVariantMap &m)
{
    return m.value(QStringLiteral("ts")).toLongLong();
}

qint64 idOf(const QVariantMap &m)
{
    return m.value(QStringLiteral("id")).toLongLong();
}

QDate dayOf(const QVariantMap &m)
{
    return QDateTime::fromMSecsSinceEpoch(tsOf(m)).date();
}
}

MessageModel::MessageModel(QObject *parent)
    : QAbstractListModel(parent)
{
    if (auto *api = SigmoApi::instance()) {
        connect(api, &SigmoApi::coreEvent, this, &MessageModel::onEvent);
        connect(api, &SigmoApi::contactsChanged, this, [this] {
            if (!m_rows.isEmpty())
                Q_EMIT dataChanged(index(0), index(int(m_rows.size()) - 1),
                                   {AuthorNameRole, BodyRole, MentionsRole, StylesRole, QuoteRole, StoryReplyRole, MessageRole});
        });
        connect(api, &SigmoApi::typingChanged, this, [this](const QString &thread) {
            if (thread == m_thread)
                Q_EMIT typingChanged();
        });
    }
}

int MessageModel::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : int(m_rows.size());
}

bool MessageModel::sameGroup(const QVariantMap &newer, const QVariantMap &older) const
{
    const auto kindN = newer.value(QStringLiteral("kind")).toString();
    const auto kindO = older.value(QStringLiteral("kind")).toString();
    if (kindN == QLatin1String("system") || kindO == QLatin1String("system") || kindN == QLatin1String("call")
        || kindO == QLatin1String("call"))
        return false;
    if (newer.value(QStringLiteral("author")) != older.value(QStringLiteral("author")))
        return false;
    if (dayOf(newer) != dayOf(older))
        return false;
    return tsOf(newer) - tsOf(older) < GroupGapMs;
}

QVariantMap MessageModel::withNames(const QVariantMap &m) const
{
    auto *api = SigmoApi::instance();
    const QVariantList mentions = m.value(QStringLiteral("mentions")).toList();
    const QVariantList styles = m.value(QStringLiteral("styles")).toList();
    QVariantMap out = m;
    if (api && (!mentions.isEmpty() || !styles.isEmpty())) {
        const QVariantMap d = api->displayText(m.value(QStringLiteral("body")).toString(), mentions, styles);
        out.insert(QStringLiteral("body"), d.value(QStringLiteral("text")));
        out.insert(QStringLiteral("mentions"), d.value(QStringLiteral("mentions")));
        out.insert(QStringLiteral("styles"), d.value(QStringLiteral("styles")));
    }
    QVariantMap quote = m.value(QStringLiteral("quote")).toMap();
    const QVariantList quoteMentions = quote.value(QStringLiteral("mentions")).toList();
    if (api && !quoteMentions.isEmpty()) {
        quote.insert(QStringLiteral("body"), api->displayText(quote.value(QStringLiteral("body")).toString(), quoteMentions)
                                                 .value(QStringLiteral("text")));
        out.insert(QStringLiteral("quote"), quote);
    }
    return out;
}

QVariant MessageModel::data(const QModelIndex &index, int role) const
{
    if (!index.isValid() || index.row() >= m_rows.size())
        return {};
    const int row = index.row();
    const auto &m = m_rows.at(row);
    auto *api = SigmoApi::instance();
    switch (role) {
    case IdRole:
        return m.value(QStringLiteral("id"));
    case AuthorRole:
        return m.value(QStringLiteral("author"));
    case AuthorNameRole: {
        if (m.value(QStringLiteral("outgoing")).toBool() || !api)
            return m.value(QStringLiteral("author_name"));
        const QString author = m.value(QStringLiteral("author")).toString();
        return author.isEmpty() ? m.value(QStringLiteral("author_name")).toString()
                                : api->contactName(author, m.value(QStringLiteral("author_name")).toString());
    }
    case OutgoingRole:
        return m.value(QStringLiteral("outgoing"));
    case TimestampRole:
        return m.value(QStringLiteral("ts"));
    case StatusRole:
        return m.value(QStringLiteral("status"));
    case BodyRole:
        return m.value(QStringLiteral("mentions")).toList().isEmpty() ? m.value(QStringLiteral("body"))
                                                                     : withNames(m).value(QStringLiteral("body"));
    case MentionsRole:
        return withNames(m).value(QStringLiteral("mentions"));
    case StylesRole:
        return withNames(m).value(QStringLiteral("styles"));
    case ViewOnceRole:
        return m.value(QStringLiteral("view_once"));
    case PollRole:
        return m.value(QStringLiteral("poll"));
    case StoryRole:
        return m.value(QStringLiteral("story"));
    case StoryReplyRole: {
        QVariantMap r = m.value(QStringLiteral("story_reply")).toMap();
        if (!r.isEmpty() && api)
            r.insert(QStringLiteral("author_name"), api->displayName(r.value(QStringLiteral("author")).toString()));
        return r.isEmpty() ? QVariant() : QVariant(r);
    }
    case SharedContactsRole:
        return m.value(QStringLiteral("contacts"));
    case CallRole:
        return m.value(QStringLiteral("call"));
    case EditedRole:
        return m.value(QStringLiteral("edited"));
    case DeletedRole:
        return m.value(QStringLiteral("deleted"));
    case KindRole:
        return m.value(QStringLiteral("kind"), QStringLiteral("text"));
    case QuoteRole: {
        const auto q = withNames(m).value(QStringLiteral("quote"));
        return q.typeId() == QMetaType::QVariantMap ? q : QVariant();
    }
    case ReactionsRole:
        return m.value(QStringLiteral("reactions"));
    case AttachmentsRole:
        return m.value(QStringLiteral("attachments"));
    case ExpiresInRole:
        return m.value(QStringLiteral("expires_in"));
    case FirstOfGroupRole: // visually topmost bubble of a run (older neighbour differs)
        return row + 1 >= m_rows.size() || !sameGroup(m, m_rows.at(row + 1));
    case LastOfGroupRole: // visually lowest bubble of a run (newer neighbour differs)
        return row == 0 || !sameGroup(m_rows.at(row - 1), m);
    case ShowDayRole:
        if (row + 1 >= m_rows.size())
            return !m_hasOlder;
        return dayOf(m) != dayOf(m_rows.at(row + 1));
    case DayTextRole:
        return api ? api->formatDay(tsOf(m)) : QString();
    case TimeTextRole:
        return api ? api->formatTime(tsOf(m)) : QString();
    case AuthorColorRole:
        return api ? api->avatarColor(m.value(QStringLiteral("author")).toString()) : QColor();
    case CanEditRole: {
        // Text (and captions); not polls, stickers, view-once media or contact cards.
        const QVariantList atts = m.value(QStringLiteral("attachments")).toList();
        const bool special = !m.value(QStringLiteral("poll")).isNull() || !m.value(QStringLiteral("view_once")).isNull()
            || !m.value(QStringLiteral("contacts")).toList().isEmpty()
            || std::any_of(atts.cbegin(), atts.cend(), [](const QVariant &a) { return a.toMap().value(QStringLiteral("sticker")).toBool(); });
        return m.value(QStringLiteral("outgoing")).toBool() && !m.value(QStringLiteral("deleted")).toBool() && !special
            && m.value(QStringLiteral("kind"), QStringLiteral("text")).toString() == QLatin1String("text")
            && QDateTime::currentMSecsSinceEpoch() - tsOf(m) < EditWindowMs;
    }
    case CanDeleteForEveryoneRole:
        return m.value(QStringLiteral("outgoing")).toBool() && !m.value(QStringLiteral("deleted")).toBool()
            && QDateTime::currentMSecsSinceEpoch() - tsOf(m) < EditWindowMs;
    case MessageRole:
        return withNames(m);
    }
    return {};
}

QHash<int, QByteArray> MessageModel::roleNames() const
{
    return {
        {IdRole, "messageId"},
        {AuthorRole, "author"},
        {AuthorNameRole, "authorName"},
        {OutgoingRole, "outgoing"},
        {TimestampRole, "timestamp"},
        {StatusRole, "status"},
        {BodyRole, "body"},
        {EditedRole, "edited"},
        {DeletedRole, "deleted"},
        {KindRole, "kind"},
        {QuoteRole, "quote"},
        {ReactionsRole, "reactions"},
        {AttachmentsRole, "attachments"},
        {ExpiresInRole, "expiresIn"},
        {FirstOfGroupRole, "firstOfGroup"},
        {LastOfGroupRole, "lastOfGroup"},
        {ShowDayRole, "showDay"},
        {DayTextRole, "dayText"},
        {TimeTextRole, "timeText"},
        {AuthorColorRole, "authorColor"},
        {CanEditRole, "canEdit"},
        {CanDeleteForEveryoneRole, "canDeleteForEveryone"},
        {MessageRole, "message"},
        {MentionsRole, "mentions"},
        {StylesRole, "styles"},
        {ViewOnceRole, "viewOnce"},
        {PollRole, "poll"},
        {StoryRole, "story"},
        {StoryReplyRole, "storyReply"},
        {SharedContactsRole, "sharedContacts"},
        {CallRole, "call"},
    };
}

void MessageModel::setThread(const QString &thread)
{
    if (thread == m_thread)
        return;
    m_thread = thread;
    m_lastMarked = 0;
    Q_EMIT threadChanged();
    reload();
    Q_EMIT typingChanged();
}

void MessageModel::setHasOlder(bool v)
{
    if (v == m_hasOlder)
        return;
    m_hasOlder = v;
    Q_EMIT hasOlderChanged();
    if (!m_rows.isEmpty())
        Q_EMIT dataChanged(index(int(m_rows.size()) - 1), index(int(m_rows.size()) - 1), {ShowDayRole});
}

void MessageModel::reload()
{
    beginResetModel();
    m_rows.clear();
    bool older = false;
    auto *api = SigmoApi::instance();
    if (!m_thread.isEmpty() && api && api->core()) {
        const auto list = api->core()
                              ->query({{QStringLiteral("q"), QStringLiteral("messages")},
                                       {QStringLiteral("thread"), m_thread},
                                       {QStringLiteral("limit"), m_pageSize}})
                              .toArray();
        // The core returns oldest first; the model holds newest first.
        for (qsizetype i = list.size() - 1; i >= 0; --i)
            m_rows.append(list.at(i).toObject().toVariantMap());
        older = list.size() >= m_pageSize;
    }
    m_hasOlder = older;
    endResetModel();
    Q_EMIT hasOlderChanged();
    Q_EMIT countChanged();
}

void MessageModel::loadOlder()
{
    auto *api = SigmoApi::instance();
    if (!m_hasOlder || m_rows.isEmpty() || !api || !api->core())
        return;
    const auto list = api->core()
                          ->query({{QStringLiteral("q"), QStringLiteral("messages")},
                                   {QStringLiteral("thread"), m_thread},
                                   {QStringLiteral("before_id"), idOf(m_rows.last())},
                                   {QStringLiteral("limit"), m_pageSize}})
                          .toArray();
    if (!list.isEmpty()) {
        const int first = int(m_rows.size());
        beginInsertRows({}, first, first + int(list.size()) - 1);
        for (qsizetype i = list.size() - 1; i >= 0; --i)
            m_rows.append(list.at(i).toObject().toVariantMap());
        endInsertRows();
        // The previous oldest row may now get or lose its day separator and group edge.
        if (first > 0)
            Q_EMIT dataChanged(index(first - 1), index(first - 1), {ShowDayRole, FirstOfGroupRole});
        Q_EMIT countChanged();
    }
    setHasOlder(list.size() >= m_pageSize);
}

QVariantMap MessageModel::get(int row) const
{
    return row >= 0 && row < m_rows.size() ? withNames(m_rows.at(row)) : QVariantMap();
}

int MessageModel::indexOfId(qint64 id) const
{
    for (int i = 0; i < m_rows.size(); ++i) {
        if (idOf(m_rows.at(i)) == id)
            return i;
    }
    return -1;
}

int MessageModel::findMessage(const QString &author, qint64 ts)
{
    for (int page = 0; page <= MaxSearchPages; ++page) {
        for (int i = 0; i < m_rows.size(); ++i) {
            const auto &m = m_rows.at(i);
            if (tsOf(m) == ts && m.value(QStringLiteral("author")).toString() == author)
                return i;
        }
        // Everything loaded is newer than the target: stop when the oldest loaded is older than ts.
        if (!m_hasOlder || (!m_rows.isEmpty() && tsOf(m_rows.last()) < ts))
            return -1;
        loadOlder();
    }
    return -1;
}

QVariantList MessageModel::search(const QString &text)
{
    QVariantList hits;
    const QString needle = text.trimmed();
    auto *api = SigmoApi::instance();
    if (needle.isEmpty() || m_thread.isEmpty() || !api || !api->core())
        return hits;
    const QJsonValue answer = api->core()->query({{QStringLiteral("q"), QStringLiteral("search")},
                                                  {QStringLiteral("thread"), m_thread},
                                                  {QStringLiteral("text"), needle},
                                                  {QStringLiteral("limit"), 200}});
    for (const auto &v : answer.toArray()) {
        const QJsonObject m = v.toObject();
        hits.append(QVariantMap{{QStringLiteral("id"), m.value(QStringLiteral("id")).toVariant()},
                                {QStringLiteral("author"), m.value(QStringLiteral("author")).toString()},
                                {QStringLiteral("ts"), m.value(QStringLiteral("ts")).toVariant()}});
    }
    return hits;
}

QStringList MessageModel::typingNames() const
{
    auto *api = SigmoApi::instance();
    return api ? api->typingNames(m_thread) : QStringList();
}

qint64 MessageModel::newestIncomingTimestamp() const
{
    for (const auto &m : m_rows) {
        if (!m.value(QStringLiteral("outgoing")).toBool())
            return tsOf(m);
    }
    return 0;
}

void MessageModel::markRead()
{
    auto *api = SigmoApi::instance();
    const qint64 ts = newestIncomingTimestamp();
    if (!api || m_thread.isEmpty() || ts <= m_lastMarked)
        return;
    if (m_lastMarked == 0 && api->thread(m_thread).value(QStringLiteral("unread")).toInt() == 0) {
        m_lastMarked = ts;
        return;
    }
    m_lastMarked = ts;
    api->markRead(m_thread, ts);
}

void MessageModel::touchNeighbours(int row)
{
    const QList<int> roles{FirstOfGroupRole, LastOfGroupRole, ShowDayRole};
    if (row - 1 >= 0)
        Q_EMIT dataChanged(index(row - 1), index(row - 1), roles);
    if (row + 1 < m_rows.size())
        Q_EMIT dataChanged(index(row + 1), index(row + 1), roles);
}

void MessageModel::onEvent(const QString &type, const QJsonObject &p)
{
    if (m_thread.isEmpty())
        return;
    if (type == QLatin1String("message_new") || type == QLatin1String("message_updated")) {
        const auto m = p.value(QStringLiteral("message")).toObject().toVariantMap();
        if (m.value(QStringLiteral("thread")).toString() != m_thread)
            return;
        const int existing = indexOfId(idOf(m));
        if (existing >= 0) {
            m_rows[existing] = m;
            Q_EMIT dataChanged(index(existing), index(existing));
            return;
        }
        if (type == QLatin1String("message_updated"))
            return; // not loaded, nothing to show
        // Insert by timestamp; normally at the top (row 0).
        int row = 0;
        while (row < m_rows.size() && tsOf(m_rows.at(row)) > tsOf(m))
            ++row;
        if (row == m_rows.size() && m_hasOlder)
            return; // older than everything loaded; it will come with the next page
        beginInsertRows({}, row, row);
        m_rows.insert(row, m);
        endInsertRows();
        touchNeighbours(row);
        Q_EMIT countChanged();
        Q_EMIT messageAdded(m.value(QStringLiteral("outgoing")).toBool());
    } else if (type == QLatin1String("message_removed")) {
        if (p.value(QStringLiteral("thread")).toString() != m_thread)
            return;
        const int row = indexOfId(p.value(QStringLiteral("id")).toInteger());
        if (row < 0)
            return;
        beginRemoveRows({}, row, row);
        m_rows.removeAt(row);
        endRemoveRows();
        // Former neighbours are now row-1 and row.
        const QList<int> roles{FirstOfGroupRole, LastOfGroupRole, ShowDayRole};
        if (row - 1 >= 0)
            Q_EMIT dataChanged(index(row - 1), index(row - 1), roles);
        if (row < m_rows.size())
            Q_EMIT dataChanged(index(row), index(row), roles);
        Q_EMIT countChanged();
    } else if (type == QLatin1String("thread_removed")) {
        if (p.value(QStringLiteral("thread")).toString() == m_thread)
            reload();
    }
}

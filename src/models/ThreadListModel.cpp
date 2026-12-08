// SPDX-License-Identifier: AGPL-3.0-or-later
#include "ThreadListModel.h"

#include "SigmoApi.h"
#include "SigmoModels.h"
#include "bridge/CoreBackend.h"
#include "platform/ContactDirectory.h"

#include <QDateTime>
#include <QJsonArray>

#include <KLocalizedString>

#include <algorithm>

namespace
{
qint64 lastTs(const QVariantMap &t)
{
    return t.value(QStringLiteral("last_ts")).toLongLong();
}

}

ThreadListModel::ThreadListModel(QObject *parent)
    : QAbstractListModel(parent)
{
    if (auto *api = SigmoApi::instance()) {
        connect(api, &SigmoApi::coreEvent, this, &ThreadListModel::onEvent);
        connect(api, &SigmoApi::typingChanged, this, [this](const QString &thread) {
            const int row = indexOf(thread);
            if (row >= 0)
                Q_EMIT dataChanged(index(row), index(row), {TypingRole});
        });
        connect(api, &SigmoApi::accountChanged, this, &ThreadListModel::reload);
        // Names and pictures from the phone book; contacts carry the numbers they are matched by.
        auto refreshNames = [this] {
            if (m_filter.isEmpty()) {
                if (!m_rows.isEmpty())
                    Q_EMIT dataChanged(index(0), index(int(m_rows.size()) - 1), {TitleRole, AvatarRole, LastAuthorRole, LastSnippetRole, ThreadRole});
            } else {
                reload();
            }
        };
        connect(api, &SigmoApi::contactsChanged, this, refreshNames);
    }
    reload();
}

void ThreadListModel::classBegin()
{
    SigmoModels::ensureImageProviders(this);
}

int ThreadListModel::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : int(m_rows.size());
}

QVariant ThreadListModel::data(const QModelIndex &index, int role) const
{
    if (!index.isValid() || index.row() >= m_rows.size())
        return {};
    const auto &t = m_rows.at(index.row());
    auto *api = SigmoApi::instance();
    switch (role) {
    case ThreadIdRole:
        return t.value(QStringLiteral("id"));
    case KindRole:
        return t.value(QStringLiteral("kind"));
    case TitleRole:
        return api ? api->resolveThread(t).value(QStringLiteral("title")) : t.value(QStringLiteral("title"));
    case AvatarRole:
        return api ? api->resolveThread(t).value(QStringLiteral("avatar")) : t.value(QStringLiteral("avatar"));
    case LastTimestampRole:
        return t.value(QStringLiteral("last_ts"));
    case LastSnippetRole: {
        const QString snippet = t.value(QStringLiteral("last_snippet")).toString();
        return api ? api->formatSnippet(snippet, t.value(QStringLiteral("last_kind")).toString(),
                                        t.value(QStringLiteral("last_mentions")).toList())
                   : snippet;
    }
    case LastAuthorRole: {
        // Display name of the author of the last message; "You" for own messages (the core leaves it empty).
        const QString aci = t.value(QStringLiteral("last_author_aci")).toString();
        const QString name = t.value(QStringLiteral("last_author")).toString();
        if (!api || t.value(QStringLiteral("last_ts")).toLongLong() <= 0)
            return name;
        if (!aci.isEmpty() && aci == api->aci())
            return i18nc("author of the last message in the chat list is the user", "You");
        if (aci.isEmpty())
            return name;
        const QString book = api->phoneBookName(api->contact(aci).value(QStringLiteral("number")).toString());
        if (!book.isEmpty())
            return book;
        return name.isEmpty() || ContactDirectory::looksLikeUuid(name) ? api->contactName(aci) : name;
    }
    case LastAuthorAciRole:
        return t.value(QStringLiteral("last_author_aci"));
    case LastFromSelfRole:
        return api && !api->aci().isEmpty() && t.value(QStringLiteral("last_author_aci")).toString() == api->aci();
    case LastStatusRole:
        return t.value(QStringLiteral("last_status"));
    case LastCallRole:
        return t.value(QStringLiteral("last_call"));
    case UnreadRole:
        return t.value(QStringLiteral("unread"));
    case MutedUntilRole:
        return t.value(QStringLiteral("muted_until"));
    case MutedRole:
        return SigmoApi::isMuted(t);
    case ArchivedRole:
        return t.value(QStringLiteral("archived"));
    case DraftRole:
        return t.value(QStringLiteral("draft"));
    case TypingRole:
        return api ? api->typingNames(t.value(QStringLiteral("id")).toString()) : QStringList();
    case BlockedRole:
        return t.value(QStringLiteral("blocked"));
    case LeftRole:
        return t.value(QStringLiteral("left"));
    case MemberCountRole:
        return t.value(QStringLiteral("member_count"));
    case TimeTextRole:
        return api ? api->formatListTime(lastTs(t)) : QString();
    case ColorRole:
        return api ? api->avatarColor(t.value(QStringLiteral("id")).toString()) : QColor();
    case ThreadRole:
        return api ? api->resolveThread(t) : t;
    }
    return {};
}

QHash<int, QByteArray> ThreadListModel::roleNames() const
{
    return {
        {ThreadIdRole, "threadId"},   {KindRole, "kind"},
        {TitleRole, "title"},         {AvatarRole, "avatar"},
        {LastTimestampRole, "lastTimestamp"}, {LastSnippetRole, "lastSnippet"},
        {LastAuthorRole, "lastAuthor"}, {UnreadRole, "unread"},
        {MutedUntilRole, "mutedUntil"}, {MutedRole, "muted"},
        {ArchivedRole, "archived"},   {DraftRole, "draft"},
        {TypingRole, "typing"},       {BlockedRole, "blocked"},
        {LeftRole, "hasLeft"},           {MemberCountRole, "memberCount"},
        {TimeTextRole, "timeText"},   {ColorRole, "avatarColor"},
        {ThreadRole, "thread"},       {LastAuthorAciRole, "lastAuthorAci"},
        {LastFromSelfRole, "lastFromSelf"}, {LastStatusRole, "lastStatus"},
        {LastCallRole, "lastCall"},
    };
}

void ThreadListModel::setArchived(bool archived)
{
    if (archived == m_archived)
        return;
    m_archived = archived;
    Q_EMIT archivedChanged();
    reload();
}

void ThreadListModel::setFilterText(const QString &text)
{
    if (text == m_filter)
        return;
    m_filter = text;
    Q_EMIT filterTextChanged();
    reload();
}

bool ThreadListModel::accepts(const QVariantMap &t) const
{
    if (m_filter.isEmpty())
        return t.value(QStringLiteral("archived")).toBool() == m_archived;
    auto *api = SigmoApi::instance();
    const QString title = api ? api->resolveThread(t).value(QStringLiteral("title")).toString() : t.value(QStringLiteral("title")).toString();
    return title.contains(m_filter, Qt::CaseInsensitive)
        || t.value(QStringLiteral("last_snippet")).toString().contains(m_filter, Qt::CaseInsensitive);
}

void ThreadListModel::reload()
{
    beginResetModel();
    m_rows.clear();
    m_otherIds.clear();
    if (auto *api = SigmoApi::instance(); api && api->core() && api->hasAccount()) {
        const auto list = api->core()->query({{QStringLiteral("q"), QStringLiteral("threads")}, {QStringLiteral("archived"), m_archived}}).toArray();
        const auto other = api->core()->query({{QStringLiteral("q"), QStringLiteral("threads")}, {QStringLiteral("archived"), !m_archived}}).toArray();
        for (const auto &v : list) {
            const auto t = v.toObject().toVariantMap();
            if (accepts(t))
                m_rows.append(t);
        }
        for (const auto &v : other) {
            const auto t = v.toObject().toVariantMap();
            m_otherIds.insert(t.value(QStringLiteral("id")).toString());
            if (!m_filter.isEmpty() && accepts(t))
                m_rows.append(t);
        }
        std::stable_sort(m_rows.begin(), m_rows.end(), [](const auto &a, const auto &b) { return lastTs(a) > lastTs(b); });
    }
    endResetModel();
    Q_EMIT countChanged();
    Q_EMIT otherCountChanged();
}

void ThreadListModel::noteOther(const QString &id, bool inOther)
{
    const qsizetype before = m_otherIds.size();
    if (inOther)
        m_otherIds.insert(id);
    else
        m_otherIds.remove(id);
    if (m_otherIds.size() != before)
        Q_EMIT otherCountChanged();
}

QStringList ThreadListModel::contactAcis() const
{
    QStringList acis;
    for (const auto &t : m_rows) {
        const QString id = t.value(QStringLiteral("id")).toString();
        if (id.startsWith(QLatin1String("c:")))
            acis << id.mid(2);
    }
    return acis;
}

int ThreadListModel::indexOf(const QString &threadId) const
{
    for (int i = 0; i < m_rows.size(); ++i) {
        if (m_rows.at(i).value(QStringLiteral("id")).toString() == threadId)
            return i;
    }
    return -1;
}

QVariantMap ThreadListModel::get(int row) const
{
    return row >= 0 && row < m_rows.size() ? m_rows.at(row) : QVariantMap();
}

void ThreadListModel::upsert(const QVariantMap &t)
{
    const QString id = t.value(QStringLiteral("id")).toString();
    const int old = indexOf(id);
    if (!accepts(t)) {
        if (old >= 0)
            removeThread(id);
        return;
    }
    // Target position by last activity.
    int target = 0;
    while (target < m_rows.size() && (target == old || lastTs(m_rows.at(target)) > lastTs(t)))
        ++target;
    if (old < 0) {
        beginInsertRows({}, target, target);
        m_rows.insert(target, t);
        endInsertRows();
        Q_EMIT countChanged();
        return;
    }
    // target counts positions in the list without the old row.
    const int dest = target > old ? target - 1 : target;
    if (dest != old) {
        beginMoveRows({}, old, old, {}, dest > old ? dest + 1 : dest);
        m_rows.move(old, dest);
        endMoveRows();
    }
    m_rows[dest] = t;
    Q_EMIT dataChanged(index(dest), index(dest));
}

void ThreadListModel::removeThread(const QString &id)
{
    const int row = indexOf(id);
    if (row < 0)
        return;
    beginRemoveRows({}, row, row);
    m_rows.removeAt(row);
    endRemoveRows();
    Q_EMIT countChanged();
}

void ThreadListModel::onEvent(const QString &type, const QJsonObject &p)
{
    if (type == QLatin1String("thread_updated") || type == QLatin1String("group_updated")) {
        auto t = p.value(QStringLiteral("thread")).toObject().toVariantMap();
        if (type == QLatin1String("group_updated") && t.isEmpty()) {
            // group_updated may carry only the id
            if (auto *api = SigmoApi::instance())
                t = api->thread(p.value(QStringLiteral("thread")).toString());
        }
        if (!t.isEmpty()) {
            upsert(t);
            noteOther(t.value(QStringLiteral("id")).toString(), t.value(QStringLiteral("archived")).toBool() != m_archived);
        }
    } else if (type == QLatin1String("thread_removed")) {
        const QString id = p.value(QStringLiteral("thread")).toString();
        removeThread(id);
        noteOther(id, false);
    }
}

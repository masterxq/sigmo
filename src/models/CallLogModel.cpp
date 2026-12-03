// SPDX-License-Identifier: AGPL-3.0-or-later
#include "CallLogModel.h"

#include "SigmoApi.h"
#include "bridge/CoreBackend.h"

#include <QJsonArray>

using namespace Qt::StringLiterals;

namespace
{
constexpr int PageSize = 50;

qint64 tsOf(const QVariantMap &m)
{
    return m.value(u"ts"_s).toLongLong();
}

QVariantMap callOf(const QVariantMap &m)
{
    return m.value(u"call"_s).toMap();
}

QList<QVariantMap> query(qint64 beforeTs)
{
    QList<QVariantMap> rows;
    auto *api = SigmoApi::instance();
    if (!api || !api->core())
        return rows;
    QJsonObject q{{u"q"_s, u"calls"_s}, {u"limit"_s, PageSize}};
    if (beforeTs > 0)
        q.insert(u"before_ts"_s, beforeTs);
    for (const QJsonValue &v : api->core()->query(q).toArray())
        rows.append(v.toObject().toVariantMap());
    return rows;
}
}

CallLogModel::CallLogModel(QObject *parent)
    : QAbstractListModel(parent)
{
    if (auto *api = SigmoApi::instance()) {
        connect(api, &SigmoApi::coreEvent, this, &CallLogModel::onEvent);
        connect(api, &SigmoApi::contactsChanged, this, [this] {
            m_threads.clear();
            if (!m_rows.isEmpty())
                Q_EMIT dataChanged(index(0), index(count() - 1), {TitleRole, AvatarRole});
        });
    }
    reload();
}

int CallLogModel::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : count();
}

QVariantMap CallLogModel::threadOf(const QString &thread) const
{
    auto it = m_threads.constFind(thread);
    if (it != m_threads.cend())
        return *it;
    auto *api = SigmoApi::instance();
    const QVariantMap t = api ? api->thread(thread) : QVariantMap();
    m_threads.insert(thread, t);
    return t;
}

QVariant CallLogModel::data(const QModelIndex &index, int role) const
{
    if (!index.isValid() || index.row() >= m_rows.size())
        return {};
    const QVariantMap &m = m_rows.at(index.row());
    const QVariantMap call = callOf(m);
    switch (role) {
    case MessageIdRole:
        return m.value(u"id"_s);
    case ThreadIdRole:
        return m.value(u"thread"_s);
    case CallIdRole:
        return call.value(u"call_id"_s);
    case TitleRole:
        return threadOf(m.value(u"thread"_s).toString()).value(u"title"_s);
    case AvatarRole:
        return threadOf(m.value(u"thread"_s).toString()).value(u"avatar"_s);
    case IncomingRole:
        return call.value(u"direction"_s).toString() == "incoming"_L1;
    case VideoRole:
        return call.value(u"video"_s).toBool();
    case OutcomeRole:
        return call.value(u"outcome"_s);
    case DurationRole:
        return call.value(u"duration_ms"_s).toLongLong();
    case TimestampRole:
        return tsOf(m);
    case TimeTextRole: {
        auto *api = SigmoApi::instance();
        return api ? api->formatListTime(tsOf(m)) : QString();
    }
    case GroupRole:
        return call.value(u"group"_s).toBool();
    }
    return {};
}

QHash<int, QByteArray> CallLogModel::roleNames() const
{
    return {
        {MessageIdRole, "messageId"},
        {ThreadIdRole, "threadId"},
        {CallIdRole, "callId"},
        {TitleRole, "title"},
        {AvatarRole, "avatar"},
        {IncomingRole, "incoming"},
        {VideoRole, "video"},
        {OutcomeRole, "outcome"},
        {DurationRole, "durationMs"},
        {TimestampRole, "timestamp"},
        {TimeTextRole, "timeText"},
        {GroupRole, "group"},
    };
}

void CallLogModel::setHasOlder(bool hasOlder)
{
    if (hasOlder == m_hasOlder)
        return;
    m_hasOlder = hasOlder;
    Q_EMIT hasOlderChanged();
}

void CallLogModel::reload()
{
    beginResetModel();
    m_threads.clear();
    m_rows = query(0);
    endResetModel();
    setHasOlder(m_rows.size() >= PageSize);
    Q_EMIT countChanged();
}

void CallLogModel::loadOlder()
{
    if (!m_hasOlder || m_rows.isEmpty())
        return;
    const QList<QVariantMap> older = query(tsOf(m_rows.last()));
    if (!older.isEmpty()) {
        beginInsertRows({}, count(), count() + int(older.size()) - 1);
        m_rows.append(older);
        endInsertRows();
        Q_EMIT countChanged();
    }
    setHasOlder(older.size() >= PageSize);
}

QStringList CallLogModel::callIds() const
{
    QStringList ids;
    for (const QVariantMap &m : m_rows)
        ids.append(callOf(m).value(u"call_id"_s).toString());
    return ids;
}

int CallLogModel::rowOfId(qint64 id) const
{
    for (int i = 0; i < m_rows.size(); ++i) {
        if (m_rows.at(i).value(u"id"_s).toLongLong() == id)
            return i;
    }
    return -1;
}

void CallLogModel::onEvent(const QString &type, const QJsonObject &payload)
{
    if (type == "message_new"_L1 || type == "message_updated"_L1) {
        const QVariantMap m = payload.value(u"message").toObject().toVariantMap();
        if (m.value(u"kind"_s).toString() != "call"_L1)
            return;
        const int existing = rowOfId(m.value(u"id"_s).toLongLong());
        if (existing >= 0) {
            m_rows[existing] = m;
            Q_EMIT dataChanged(index(existing), index(existing));
            return;
        }
        int row = 0;
        while (row < m_rows.size() && tsOf(m_rows.at(row)) > tsOf(m))
            ++row;
        if (row == m_rows.size() && m_hasOlder)
            return; // comes with the next page
        beginInsertRows({}, row, row);
        m_rows.insert(row, m);
        endInsertRows();
        Q_EMIT countChanged();
    } else if (type == "message_removed"_L1) {
        const int row = rowOfId(payload.value(u"id").toInteger());
        if (row < 0)
            return;
        beginRemoveRows({}, row, row);
        m_rows.removeAt(row);
        endRemoveRows();
        Q_EMIT countChanged();
    } else if (type == "thread_updated"_L1 || type == "thread_removed"_L1) {
        // Names and pictures of the chats; a removed chat takes its calls along.
        if (type == "thread_removed"_L1) {
            reload();
            return;
        }
        // Only that chat's rows (thread_updated comes with every new message of any chat).
        const QString thread = payload.value(u"thread").toObject().value(u"id").toString();
        m_threads.remove(thread);
        for (int i = 0; i < m_rows.size(); ++i) {
            if (m_rows.at(i).value(u"thread"_s).toString() == thread)
                Q_EMIT dataChanged(index(i), index(i), {TitleRole, AvatarRole});
        }
    }
}

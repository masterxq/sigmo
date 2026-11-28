// SPDX-License-Identifier: AGPL-3.0-or-later
#include "GroupMemberModel.h"

#include "SigmoApi.h"
#include "bridge/CoreBackend.h"

#include <KLocalizedString>

#include <algorithm>

GroupMemberModel::GroupMemberModel(QObject *parent)
    : QAbstractListModel(parent)
{
    if (auto *api = SigmoApi::instance()) {
        connect(api, &SigmoApi::coreEvent, this, &GroupMemberModel::onEvent);
        // Names and pictures only: the rows stay.
        connect(api, &SigmoApi::contactsChanged, this, [this] {
            if (!m_rows.isEmpty())
                Q_EMIT dataChanged(index(0), index(int(m_rows.size()) - 1), {NameRole, AvatarRole, SubtitleRole});
        });
    }
}

int GroupMemberModel::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : int(m_rows.size());
}

QVariant GroupMemberModel::data(const QModelIndex &index, int role) const
{
    if (!index.isValid() || index.row() >= m_rows.size())
        return {};
    const auto &m = m_rows.at(index.row());
    auto *api = SigmoApi::instance();
    const QString aci = m.value(QStringLiteral("aci")).toString();
    const bool isSelf = api && aci == api->aci();
    switch (role) {
    case AciRole:
        return aci;
    case NameRole:
        if (isSelf)
            return i18nc("the user themself in a member list", "You");
        return api ? api->contactName(aci, m.value(QStringLiteral("name")).toString()) : m.value(QStringLiteral("name"));
    case RoleRole:
        return m.value(QStringLiteral("role"));
    case IsAdminRole:
        return m.value(QStringLiteral("role")).toString() == QLatin1String("admin");
    case PendingRole:
        return m.value(QStringLiteral("pending")).toBool();
    case RequestingRole:
        return m.value(QStringLiteral("requesting")).toBool();
    case AvatarRole:
        if (isSelf)
            return api->profile().value(QStringLiteral("avatar"));
        return api ? api->contactAvatar(aci) : QVariant();
    case IsSelfRole:
        return isSelf;
    case ColorRole:
        return api ? api->avatarColor(QStringLiteral("c:") + aci) : QColor();
    case SubtitleRole: {
        if (m.value(QStringLiteral("pending")).toBool())
            return i18n("Invited");
        if (m.value(QStringLiteral("requesting")).toBool())
            return i18n("Asks to join");
        const QString number = api ? api->contact(aci).value(QStringLiteral("number")).toString() : QString();
        return number.isEmpty() ? QString() : api->formatPhone(number);
    }
    }
    return {};
}

QHash<int, QByteArray> GroupMemberModel::roleNames() const
{
    return {
        {AciRole, "aci"},         {NameRole, "name"},     {RoleRole, "role"},
        {IsAdminRole, "isAdmin"}, {PendingRole, "pending"}, {AvatarRole, "avatar"},
        {IsSelfRole, "isSelf"},   {ColorRole, "avatarColor"}, {SubtitleRole, "subtitle"},
        {RequestingRole, "requesting"},
    };
}

void GroupMemberModel::setGroup(const QString &group)
{
    if (group == m_group)
        return;
    m_group = group;
    Q_EMIT groupChanged();
    reload();
}

QStringList GroupMemberModel::memberAcis() const
{
    QStringList out;
    for (const auto &m : m_rows)
        out << m.value(QStringLiteral("aci")).toString();
    return out;
}

QVariantMap GroupMemberModel::member(const QString &aci) const
{
    for (int row = 0; row < m_rows.size(); ++row) {
        if (m_rows.at(row).value(QStringLiteral("aci")).toString() != aci)
            continue;
        QVariantMap out;
        const auto roles = roleNames();
        for (auto it = roles.cbegin(); it != roles.cend(); ++it)
            out.insert(QString::fromLatin1(it.value()), data(index(row), it.key()));
        return out;
    }
    return {};
}

void GroupMemberModel::reload()
{
    beginResetModel();
    m_rows.clear();
    m_info.clear();
    m_memberCount = 0;
    m_pendingCount = 0;
    auto *api = SigmoApi::instance();
    if (api && !m_group.isEmpty()) {
        m_info = api->group(m_group);
        QList<QVariantMap> members;
        for (const auto &v : m_info.value(QStringLiteral("members")).toList())
            members << v.toMap();
        const QString self = api->aci();
        std::stable_sort(members.begin(), members.end(), [&](const auto &a, const auto &b) {
            // You first, then admins, then by name.
            const bool sa = a.value(QStringLiteral("aci")).toString() == self;
            const bool sb = b.value(QStringLiteral("aci")).toString() == self;
            if (sa != sb)
                return sa;
            const bool aa = a.value(QStringLiteral("role")).toString() == QLatin1String("admin");
            const bool ab = b.value(QStringLiteral("role")).toString() == QLatin1String("admin");
            if (aa != ab)
                return aa;
            return QString::localeAwareCompare(a.value(QStringLiteral("name")).toString(), b.value(QStringLiteral("name")).toString()) < 0;
        });
        m_rows = members;
        m_memberCount = int(members.size());
        for (const auto &v : m_info.value(QStringLiteral("pending")).toList()) {
            auto p = v.toMap();
            p.insert(QStringLiteral("pending"), true);
            m_rows << p;
            ++m_pendingCount;
        }
        for (const auto &v : m_info.value(QStringLiteral("requesting")).toList()) {
            auto r = v.toMap();
            r.insert(QStringLiteral("requesting"), true);
            m_rows << r;
        }
    }
    endResetModel();
    Q_EMIT loaded();
}

void GroupMemberModel::onEvent(const QString &type, const QJsonObject &p)
{
    // Membership changes come as group_updated; thread_updated follows every message and changes no member.
    if (!m_group.isEmpty() && type == QLatin1String("group_updated") && p.value(QStringLiteral("thread")).toString() == m_group)
        reload();
}

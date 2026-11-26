// SPDX-License-Identifier: AGPL-3.0-or-later
#include "ContactModel.h"

#include "SigmoApi.h"
#include "bridge/CoreBackend.h"

#include <QJsonArray>

#include <algorithm>

ContactModel::ContactModel(QObject *parent)
    : QAbstractListModel(parent)
{
    if (auto *api = SigmoApi::instance())
        connect(api, &SigmoApi::contactsChanged, this, &ContactModel::reload);
    connect(this, &ContactModel::includeBlockedChanged, this, &ContactModel::reload);
    reload();
}

int ContactModel::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : int(m_rows.size());
}

QVariant ContactModel::data(const QModelIndex &index, int role) const
{
    if (!index.isValid() || index.row() >= m_rows.size())
        return {};
    const auto &c = m_rows.at(index.row());
    const QString aci = c.value(QStringLiteral("aci")).toString();
    switch (role) {
    case AciRole:
        return aci;
    case NameRole:
        return c.value(QStringLiteral("name"));
    case NumberRole:
        return c.value(QStringLiteral("number"));
    case UsernameRole:
        return c.value(QStringLiteral("username"));
    case AvatarRole:
        return c.value(QStringLiteral("avatar"));
    case BlockedRole:
        return c.value(QStringLiteral("blocked"));
    case SelectedRole:
        return m_selected.contains(aci);
    case ColorRole:
        // Same key as the contact's thread, so list and chat avatars match.
        return SigmoApi::instance() ? SigmoApi::instance()->avatarColor(QStringLiteral("c:") + aci) : QColor();
    case SectionRole: {
        const QString name = c.value(QStringLiteral("name")).toString();
        return name.isEmpty() ? QStringLiteral("#") : name.left(1).toUpper();
    }
    case SubtitleRole: {
        const QString number = c.value(QStringLiteral("number")).toString();
        if (!number.isEmpty())
            return SigmoApi::instance() ? SigmoApi::instance()->formatPhone(number) : number;
        const QString user = c.value(QStringLiteral("username")).toString();
        return user.isEmpty() ? QString() : QStringLiteral("@") + user;
    }
    }
    return {};
}

QHash<int, QByteArray> ContactModel::roleNames() const
{
    return {
        {AciRole, "aci"},         {NameRole, "name"},       {NumberRole, "number"},
        {UsernameRole, "username"}, {AvatarRole, "avatar"}, {BlockedRole, "blocked"},
        {SelectedRole, "selected"}, {ColorRole, "avatarColor"}, {SectionRole, "section"},
        {SubtitleRole, "subtitle"},
    };
}

void ContactModel::setFilterText(const QString &text)
{
    if (text == m_filter)
        return;
    m_filter = text;
    Q_EMIT filterTextChanged();
    reload();
}

void ContactModel::setExcluded(const QStringList &list)
{
    if (list == m_excluded)
        return;
    m_excluded = list;
    Q_EMIT excludedChanged();
    reload();
}

QStringList ContactModel::selected() const
{
    return m_selectionOrder;
}

void ContactModel::reload()
{
    beginResetModel();
    m_rows.clear();
    auto *api = SigmoApi::instance();
    if (api && api->core()) {
        QJsonObject q{{QStringLiteral("q"), QStringLiteral("contacts")}};
        if (!m_filter.isEmpty())
            q.insert(QStringLiteral("filter"), m_filter);
        const QString self = api->aci();
        for (const auto &v : api->core()->query(q).toArray()) {
            const auto c = v.toObject().toVariantMap();
            const QString aci = c.value(QStringLiteral("aci")).toString();
            if (aci == self || m_excluded.contains(aci))
                continue;
            if (!m_includeBlocked && c.value(QStringLiteral("blocked")).toBool())
                continue;
            m_rows.append(c);
        }
        std::sort(m_rows.begin(), m_rows.end(), [](const auto &a, const auto &b) {
            return QString::localeAwareCompare(a.value(QStringLiteral("name")).toString(), b.value(QStringLiteral("name")).toString()) < 0;
        });
    }
    endResetModel();
    Q_EMIT countChanged();
}

void ContactModel::toggleSelected(const QString &aci)
{
    if (m_selected.remove(aci))
        m_selectionOrder.removeAll(aci);
    else {
        m_selected.insert(aci);
        m_selectionOrder.append(aci);
    }
    for (int i = 0; i < m_rows.size(); ++i) {
        if (m_rows.at(i).value(QStringLiteral("aci")).toString() == aci)
            Q_EMIT dataChanged(index(i), index(i), {SelectedRole});
    }
    Q_EMIT selectedChanged();
}

void ContactModel::clearSelection()
{
    m_selected.clear();
    m_selectionOrder.clear();
    if (!m_rows.isEmpty())
        Q_EMIT dataChanged(index(0), index(int(m_rows.size()) - 1), {SelectedRole});
    Q_EMIT selectedChanged();
}

QVariantMap ContactModel::get(int row) const
{
    return row >= 0 && row < m_rows.size() ? m_rows.at(row) : QVariantMap();
}

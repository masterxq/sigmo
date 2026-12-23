// SPDX-License-Identifier: AGPL-3.0-or-later
#include "ContactModel.h"

#include "SigmoApi.h"
#include "SigmoModels.h"
#include "platform/ContactDirectory.h"
#include "platform/PhoneNumbers.h"


#include <algorithm>

ContactModel::ContactModel(QObject *parent)
    : QAbstractListModel(parent)
{
    if (auto *api = SigmoApi::instance()) {
        connect(api, &SigmoApi::contactsChanged, this, &ContactModel::reload);
    }
    connect(this, &ContactModel::includeBlockedChanged, this, &ContactModel::reload);
    connect(this, &ContactModel::includePhoneBookChanged, this, &ContactModel::reload);
    reload();
}

void ContactModel::classBegin()
{
    SigmoModels::ensureImageProviders(this);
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
    const bool phoneBook = c.value(QStringLiteral("kind")).toString() == QLatin1String("phonebook");
    switch (role) {
    case KindRole:
        return phoneBook ? QStringLiteral("phonebook") : QStringLiteral("signal");
    case AciRole:
        return aci;
    case NameRole:
        return c.value(QStringLiteral("name"));
    case NumberRole:
        return c.value(QStringLiteral("number")).toString();
    case UsernameRole:
        return c.value(QStringLiteral("username")).toString();
    case AvatarRole: {
        // Asked per row on screen: the first question for a phone book picture loads it.
        ContactDirectory *dir = SigmoApi::instance() ? SigmoApi::instance()->contacts() : nullptr;
        if (!dir)
            return QString();
        return phoneBook ? dir->phoneBookPhotoUrl(c.value(QStringLiteral("number")).toString())
                         : dir->avatar(aci, c.value(QStringLiteral("avatar")).toString());
    }
    case BlockedRole:
        return c.value(QStringLiteral("blocked")).toBool();
    case SelectedRole:
        return m_selected.contains(aci);
    case ColorRole:
        // Same key as the contact's thread, so list and chat avatars match.
        if (!SigmoApi::instance())
            return QColor();
        return SigmoApi::instance()->avatarColor(phoneBook ? QString(QStringLiteral("p:") + c.value(QStringLiteral("number")).toString())
                                                           : QString(QStringLiteral("c:") + aci));
    case SectionRole: {
        const QString name = c.value(QStringLiteral("name")).toString();
        const QString letter = name.isEmpty() || !name.at(0).isLetter() ? QStringLiteral("#") : name.left(1).toUpper();
        return phoneBook ? QString(QStringLiteral("pb:") + letter) : letter;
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
        {SubtitleRole, "subtitle"}, {KindRole, "kind"},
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
    int hidden = 0;
    auto *api = SigmoApi::instance();
    ContactDirectory *dir = api ? api->contacts() : nullptr;
    if (dir) {
        // Filtered here rather than by the core: the shown name may come from the phone book.
        const QString self = api->aci();
        const QString filter = m_filter.trimmed();
        for (const ContactDirectory::Contact &c : dir->contacts()) {
            if (c.aci == self || m_excluded.contains(c.aci))
                continue;
            if (!m_includeBlocked && c.blocked)
                continue;
            // Nothing to recognise the person by (only the ACI is known): not offered for new chats.
            if ((c.name.isEmpty() || ContactDirectory::looksLikeUuid(c.name)) && c.number.isEmpty() && c.username.isEmpty()) {
                ++hidden;
                continue;
            }
            const QString name = dir->displayName(c.aci, c.name);
            if (!filter.isEmpty()) {
                const bool hit = name.contains(filter, Qt::CaseInsensitive) || c.name.contains(filter, Qt::CaseInsensitive)
                    || c.username.contains(filter, Qt::CaseInsensitive) || PhoneNumbers::matchesDigits(c.number, filter);
                if (!hit)
                    continue;
            }
            m_rows.append(QVariantMap{{QStringLiteral("aci"), c.aci},
                                      {QStringLiteral("name"), name},
                                      {QStringLiteral("number"), c.number},
                                      {QStringLiteral("username"), c.username},
                                      {QStringLiteral("avatar"), c.avatar},
                                      {QStringLiteral("blocked"), c.blocked}});
        }
        std::sort(m_rows.begin(), m_rows.end(), [](const auto &a, const auto &b) {
            return QString::localeAwareCompare(a.value(QStringLiteral("name")).toString(), b.value(QStringLiteral("name")).toString()) < 0;
        });
    }
    m_phoneBookCount = 0;
    if (m_includePhoneBook && dir && dir->phoneBookActive()) {
        for (auto e : dir->phoneBookEntries(m_filter, true)) {
            e.insert(QStringLiteral("kind"), QStringLiteral("phonebook"));
            m_rows.append(e);
            ++m_phoneBookCount;
        }
    }
    endResetModel();
    Q_EMIT countChanged();
    if (hidden != m_hiddenCount) {
        m_hiddenCount = hidden;
        Q_EMIT hiddenCountChanged();
    }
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

QString ContactModel::firstPhoneBookSection() const
{
    if (m_phoneBookCount == 0)
        return {};
    return data(index(int(m_rows.size()) - m_phoneBookCount), SectionRole).toString();
}

QVariantMap ContactModel::get(int row) const
{
    return row >= 0 && row < m_rows.size() ? m_rows.at(row) : QVariantMap();
}

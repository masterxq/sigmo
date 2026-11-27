// SPDX-License-Identifier: AGPL-3.0-or-later
#include "PhoneBookModel.h"

#include "SigmoApi.h"
#include "SigmoModels.h"
#include "platform/ContactDirectory.h"


PhoneBookModel::PhoneBookModel(QObject *parent)
    : QAbstractListModel(parent)
{
    if (auto *api = SigmoApi::instance()) {
        connect(api, &SigmoApi::contactsChanged, this, &PhoneBookModel::reload);
    }
    reload();
}

void PhoneBookModel::classBegin()
{
    m_complete = false;
    SigmoModels::ensureImageProviders(this);
}

void PhoneBookModel::componentComplete()
{
    m_complete = true;
    reload();
}

int PhoneBookModel::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : int(m_rows.size());
}

QVariant PhoneBookModel::data(const QModelIndex &index, int role) const
{
    if (!index.isValid() || index.row() >= m_rows.size())
        return {};
    const auto &e = m_rows.at(index.row());
    auto *api = SigmoApi::instance();
    const QString number = e.value(QStringLiteral("number")).toString();
    switch (role) {
    case NameRole:
        return e.value(QStringLiteral("name"));
    case NumberRole:
        return number;
    case SubtitleRole:
        return api ? api->formatPhone(number) : number;
    case PhotoRole:
        return api ? api->phoneBookPhoto(number) : QString();
    case SectionRole: {
        const QString name = e.value(QStringLiteral("name")).toString();
        return name.isEmpty() || !name.at(0).isLetter() ? QStringLiteral("#") : name.left(1).toUpper();
    }
    case ColorKeyRole:
        return QString(QStringLiteral("p:") + number);
    }
    return {};
}

QHash<int, QByteArray> PhoneBookModel::roleNames() const
{
    return {
        {NameRole, "name"},     {NumberRole, "number"},   {SubtitleRole, "subtitle"},
        {PhotoRole, "photo"},   {SectionRole, "section"}, {ColorKeyRole, "colorKey"},
    };
}

void PhoneBookModel::setFilterText(const QString &text)
{
    if (text == m_filter)
        return;
    m_filter = text;
    Q_EMIT filterTextChanged();
    reload();
}

void PhoneBookModel::setExcludeSignalContacts(bool exclude)
{
    if (exclude == m_excludeSignal)
        return;
    m_excludeSignal = exclude;
    Q_EMIT excludeSignalContactsChanged();
    reload();
}

void PhoneBookModel::reload()
{
    if (!m_complete)
        return;
    beginResetModel();
    auto *api = SigmoApi::instance();
    const bool active = api && api->phoneBookActive();
    m_rows = active ? api->contacts()->phoneBookEntries(m_filter, m_excludeSignal) : QList<QVariantMap>();
    endResetModel();
    Q_EMIT countChanged();
    if (active != m_active) {
        m_active = active;
        Q_EMIT activeChanged();
    }
}

QVariantMap PhoneBookModel::get(int row) const
{
    return row >= 0 && row < m_rows.size() ? m_rows.at(row) : QVariantMap();
}

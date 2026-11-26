// SPDX-License-Identifier: AGPL-3.0-or-later
#include "PhoneBookModel.h"

#include "SigmoApi.h"
#include "SigmoModels.h"
#include "bridge/CoreBackend.h"

#include <QJsonArray>
#include <QRegularExpression>
#include <QSet>

PhoneBookModel::PhoneBookModel(QObject *parent)
    : QAbstractListModel(parent)
{
    if (auto *api = SigmoApi::instance()) {
        connect(api, &SigmoApi::phoneBookChanged, this, &PhoneBookModel::reload);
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

namespace
{
bool matches(const QVariantMap &entry, const QString &filter)
{
    const QString f = filter.trimmed();
    if (f.isEmpty())
        return true;
    if (entry.value(QStringLiteral("name")).toString().contains(f, Qt::CaseInsensitive))
        return true;
    // Digits typed in any format match the number ("0151 23", "+49151").
    QString digits = f;
    digits.remove(QRegularExpression(QStringLiteral("[^0-9]")));
    if (digits.startsWith(QLatin1Char('0')))
        digits.remove(0, 1);
    return digits.size() >= 3 && entry.value(QStringLiteral("number")).toString().contains(digits);
}
}

QSet<QString> PhoneBookModel::signalNumbers()
{
    QSet<QString> numbers;
    auto *api = SigmoApi::instance();
    if (!api)
        return numbers;
    if (api->core()) {
        for (const auto &v : api->core()->query({{QStringLiteral("q"), QStringLiteral("contacts")}}).toArray()) {
            const QString n = v.toObject().value(QStringLiteral("number")).toString();
            if (!n.isEmpty())
                numbers.insert(n);
        }
    }
    if (!api->phoneNumber().isEmpty())
        numbers.insert(api->phoneNumber());
    return numbers;
}

QList<QVariantMap> PhoneBookModel::collect(const QString &filter, const QSet<QString> &skipNumbers)
{
    QList<QVariantMap> rows;
    auto *api = SigmoApi::instance();
    if (!api || !api->phoneBookActive())
        return rows;
    for (const auto &v : api->phoneBookEntries()) {
        const auto e = v.toMap();
        if (skipNumbers.contains(e.value(QStringLiteral("number")).toString()) || !matches(e, filter))
            continue;
        rows.append(e);
    }
    return rows;
}

void PhoneBookModel::reload()
{
    if (!m_complete)
        return;
    beginResetModel();
    auto *api = SigmoApi::instance();
    const bool active = api && api->phoneBookActive();
    QSet<QString> skip;
    if (active && m_excludeSignal)
        skip = signalNumbers();
    else if (api && !api->phoneNumber().isEmpty())
        skip.insert(api->phoneNumber());
    m_rows = collect(m_filter, skip);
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

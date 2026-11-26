// SPDX-License-Identifier: AGPL-3.0-or-later
#include "AddressBook.h"

#include "PhoneNumbers.h"

#include <QAbstractItemModel>
#include <QLoggingCategory>
#include <QPixmap>
#include <QTimer>
#include <QVariantMap>

#include <algorithm>

#if SIGMO_HAVE_KPEOPLE
#include <KPeople/PersonsModel>
#include <KPeopleBackend/AbstractContact>
#endif

Q_LOGGING_CATEGORY(lcAddressBook, "sigmo.platform.addressbook")

using namespace Qt::StringLiterals;

namespace
{
// Same values as KPeople::PersonsModel::Role, so a plain model can stand in for tests.
enum Role {
    FormattedNameRole = Qt::DisplayRole,
    PhotoRole = Qt::DecorationRole,
    PersonUriRole = Qt::UserRole,
    PhoneNumberRole = Qt::UserRole + 4,
    PhotoImageProviderUri = Qt::UserRole + 5,
};

#if SIGMO_HAVE_KPEOPLE
static_assert(int(KPeople::PersonsModel::PhoneNumberRole) == PhoneNumberRole);
static_assert(int(KPeople::PersonsModel::PhotoImageProviderUri) == PhotoImageProviderUri);
static_assert(int(KPeople::PersonsModel::PersonUriRole) == PersonUriRole);
#endif

QStringList toStrings(const QVariant &v)
{
    if (v.canConvert<QStringList>() && v.typeId() != QMetaType::QString) {
        return v.toStringList();
    }
    const QString s = v.toString();
    return s.isEmpty() ? QStringList{} : QStringList{s};
}
}

AddressBook::AddressBook(QObject *parent)
    : QObject(parent)
{
}

AddressBook::~AddressBook() = default;

bool AddressBook::isSupported()
{
    return SIGMO_HAVE_KPEOPLE;
}

bool AddressBook::isEnabled() const
{
    return m_enabled;
}

bool AddressBook::isReady() const
{
    return m_model != nullptr && !m_rebuildPending;
}

void AddressBook::setDefaultCallingCode(const QString &code)
{
    if (code == m_defaultCallingCode) {
        return;
    }
    m_defaultCallingCode = code;
    if (m_model) {
        scheduleRebuild();
    }
}

QString AddressBook::defaultCallingCode() const
{
    return m_defaultCallingCode;
}

void AddressBook::setSourceModel(QAbstractItemModel *model)
{
    m_ownedModel.reset();
    attach(model);
}

void AddressBook::setEnabled(bool enabled)
{
    if (enabled == m_enabled) {
        return;
    }
    m_enabled = enabled;
    if (enabled) {
#if SIGMO_HAVE_KPEOPLE
        if (!m_model) {
            auto *people = new KPeople::PersonsModel();
            m_ownedModel.reset(people);
            connect(people, &KPeople::PersonsModel::modelInitialized, this, [this](bool ok) {
                if (!ok) {
                    qCWarning(lcAddressBook) << "address book backends failed to load";
                }
                scheduleRebuild();
            });
            attach(people);
        }
#else
        if (!m_model) {
            qCInfo(lcAddressBook) << "built without KPeople, address book stays empty";
        }
#endif
        if (m_model) {
            scheduleRebuild();
        }
    } else {
        if (m_ownedModel) {
            m_model = nullptr;
            m_ownedModel.reset();
        }
        m_index.clear();
        m_contacts.clear();
        Q_EMIT changed();
    }
    Q_EMIT enabledChanged(enabled);
}

void AddressBook::attach(QAbstractItemModel *model)
{
    if (m_model) {
        disconnect(m_model, nullptr, this, nullptr);
    }
    m_model = model;
    if (!m_model) {
        return;
    }
    connect(m_model, &QAbstractItemModel::modelReset, this, &AddressBook::scheduleRebuild);
    connect(m_model, &QAbstractItemModel::rowsInserted, this, &AddressBook::scheduleRebuild);
    connect(m_model, &QAbstractItemModel::rowsRemoved, this, &AddressBook::scheduleRebuild);
    connect(m_model, &QAbstractItemModel::dataChanged, this, &AddressBook::scheduleRebuild);
    connect(m_model, &QAbstractItemModel::layoutChanged, this, &AddressBook::scheduleRebuild);
    connect(m_model, &QObject::destroyed, this, [this] {
        m_model = nullptr;
    });
    scheduleRebuild();
}

void AddressBook::scheduleRebuild()
{
    if (m_rebuildPending) {
        return;
    }
    m_rebuildPending = true;
    // Coalesce bursts of model signals while backends load.
    QTimer::singleShot(0, this, &AddressBook::rebuild);
}

void AddressBook::rebuild()
{
    m_rebuildPending = false;
    m_index.clear();
    m_contacts.clear();
    if (!m_model || !m_enabled) {
        Q_EMIT changed();
        return;
    }
#if SIGMO_HAVE_KPEOPLE
    auto *people = qobject_cast<KPeople::PersonsModel *>(m_model);
#endif
    const int rows = m_model->rowCount();
    for (int row = 0; row < rows; ++row) {
        const QModelIndex idx = m_model->index(row, 0);
        QStringList numbers = toStrings(idx.data(PhoneNumberRole));
#if SIGMO_HAVE_KPEOPLE
        if (people) {
            numbers += toStrings(people->contactCustomProperty(idx, KPeople::AbstractContact::AllPhoneNumbersProperty));
        }
#endif
        if (numbers.isEmpty()) {
            continue;
        }
        Contact contact{idx.data(FormattedNameRole).toString(), idx.data(PhotoImageProviderUri).toUrl(), idx.data(PersonUriRole).toString()};
        for (const QString &raw : std::as_const(numbers)) {
            const QString e164 = PhoneNumbers::toE164(raw, m_defaultCallingCode);
            if (e164.isEmpty() || m_index.contains(e164)) {
                continue;
            }
            m_index.insert(e164, row);
            m_contacts.insert(e164, contact);
        }
    }
    qCDebug(lcAddressBook) << "address book has" << m_index.size() << "numbers";
    Q_EMIT changed();
}

AddressBook::Contact AddressBook::lookup(const QString &e164) const
{
    return m_contacts.value(e164);
}

QString AddressBook::nameFor(const QString &e164) const
{
    return m_contacts.value(e164).name;
}

QUrl AddressBook::photoFor(const QString &e164) const
{
    return m_contacts.value(e164).photo;
}

QImage AddressBook::photoImage(const QString &e164) const
{
    const auto it = m_index.constFind(e164);
    if (it == m_index.cend() || !m_model) {
        return {};
    }
    // Only real pictures: KPeople answers with a theme icon for people without one.
    const QVariant v = m_model->index(*it, 0).data(PhotoRole);
    if (v.typeId() == QMetaType::QImage) {
        return v.value<QImage>();
    }
    if (v.typeId() == QMetaType::QPixmap) {
        return v.value<QPixmap>().toImage();
    }
    return {};
}

bool AddressBook::hasPhoto(const QString &e164) const
{
    return !photoImage(e164).isNull();
}

QList<AddressBook::Entry> AddressBook::entries() const
{
    QList<Entry> list;
    list.reserve(m_contacts.size());
    for (auto it = m_contacts.cbegin(); it != m_contacts.cend(); ++it) {
        list.append({it->name, it.key(), it->personUri});
    }
    std::sort(list.begin(), list.end(), [](const Entry &a, const Entry &b) {
        const int c = QString::localeAwareCompare(a.name, b.name);
        return c != 0 ? c < 0 : a.number < b.number;
    });
    return list;
}

QVariantList AddressBook::entryList() const
{
    QVariantList out;
    const auto list = entries();
    out.reserve(list.size());
    for (const Entry &e : list) {
        out.append(QVariantMap{{u"name"_s, e.name}, {u"number"_s, e.number}, {u"uri"_s, e.personUri}});
    }
    return out;
}

int AddressBook::size() const
{
    return m_index.size();
}

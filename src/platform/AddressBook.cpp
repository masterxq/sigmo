// SPDX-License-Identifier: AGPL-3.0-or-later
#include "AddressBook.h"

#include "PhoneNumbers.h"

#include <QAbstractItemModel>
#include <QElapsedTimer>
#include <QLoggingCategory>
#include <QPixmap>
#include <QUrl>

#include <algorithm>
#include <utility>

#if SIGMO_HAVE_KPEOPLE
#include <KPeople/PersonsModel>
#include <KPeopleBackend/AbstractContact>
#endif

#include "log/LogCategories.h"

using namespace Qt::StringLiterals;

namespace
{
// Same values as KPeople::PersonsModel::Role, so a plain model can stand in for tests.
enum Role {
    FormattedNameRole = Qt::DisplayRole,
    PhotoRole = Qt::DecorationRole,
    PersonUriRole = Qt::UserRole,
    PhoneNumberRole = Qt::UserRole + 4,
};

#if SIGMO_HAVE_KPEOPLE
static_assert(int(KPeople::PersonsModel::PhoneNumberRole) == PhoneNumberRole);
static_assert(int(KPeople::PersonsModel::PersonUriRole) == PersonUriRole);
#endif

// Time for one piece of reading, then the event loop goes on (a frame has 16 ms, on a phone everything takes longer).
constexpr qint64 PieceMs = 2;
// Changes after the first complete reading come in bursts (a synchronisation): gathered for this time.
constexpr int GatherMs = 100;
// From the first look-up to the loading of KPeople, which takes its time in one go: whoever looks names up is often
// about to draw, and gets its frame first.
constexpr int StartDelayMs = 100;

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
    m_timer.setSingleShot(true);
    connect(&m_timer, &QTimer::timeout, this, &AddressBook::readSome);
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

void AddressBook::setDefaultCallingCode(const QString &code)
{
    if (code == m_defaultCallingCode) {
        return;
    }
    m_defaultCallingCode = code;
    markAll();
}

QString AddressBook::defaultCallingCode() const
{
    return m_defaultCallingCode;
}

void AddressBook::setSourceModel(QAbstractItemModel *model)
{
    m_ownedModel.reset();
    attach(model);
    markAll();
}

void AddressBook::setEnabled(bool enabled)
{
    if (enabled == m_enabled) {
        return;
    }
    m_enabled = enabled;
    if (!enabled) {
        stop();
        Q_EMIT changed();
    }
    Q_EMIT enabledChanged(enabled);
}

void AddressBook::prepare() const
{
    if (m_enabled && !m_started && !m_timer.isActive()) {
        const_cast<AddressBook *>(this)->m_timer.start(StartDelayMs);
    }
}

void AddressBook::start()
{
    m_started = true;
    // Also an empty phone book is an answer.
    m_announce = true;
#if SIGMO_HAVE_KPEOPLE
    if (!m_model) {
        // Loads the contacts of every source at once.
        QElapsedTimer timer;
        timer.start();
        auto *people = new KPeople::PersonsModel();
        m_ownedModel.reset(people);
        connect(people, &KPeople::PersonsModel::modelInitialized, this, [](bool ok) {
            if (!ok) {
                qCWarning(lcContacts) << "address book backends failed to load";
            }
        });
        attach(people);
        qCDebug(lcContacts) << "KPeople loaded in" << timer.elapsed() << "ms";
    }
#else
    if (!m_model) {
        qCInfo(lcContacts) << "built without KPeople, address book stays empty";
    }
#endif
    markAll();
}

void AddressBook::stop()
{
    m_timer.stop();
    if (m_ownedModel) {
        m_model = nullptr;
        m_ownedModel.reset();
    }
    m_started = false;
    m_loaded = false;
    m_announce = false;
    m_byNumber.clear();
    m_sameNumber.clear();
    m_people.clear();
    m_next = 0;
    forgetSorted();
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
    connect(m_model, &QAbstractItemModel::modelReset, this, &AddressBook::markAll);
    connect(m_model, &QAbstractItemModel::layoutChanged, this, &AddressBook::markAll);
    connect(m_model, &QAbstractItemModel::rowsMoved, this, &AddressBook::markAll);
    // Rows below a person are its contacts (merged people): a change of that person.
    connect(m_model, &QAbstractItemModel::rowsInserted, this, [this](const QModelIndex &parent, int first, int last) {
        if (parent.isValid()) {
            markDirty(parent.row(), parent.row());
        } else if (isReading()) {
            for (int row = first; row <= last; ++row) {
                m_people.insert(m_people.begin() + row, std::make_unique<Person>());
            }
            markDirty(first, last);
        }
    });
    connect(m_model, &QAbstractItemModel::rowsRemoved, this, [this](const QModelIndex &parent, int first, int last) {
        if (parent.isValid()) {
            markDirty(parent.row(), parent.row());
        } else if (isReading()) {
            for (int row = first; row <= last; ++row) {
                removeNumbers(m_people[size_t(row)].get());
            }
            m_people.erase(m_people.begin() + first, m_people.begin() + last + 1);
            m_next = std::min(m_next, first);
            m_announce = true;
            schedule();
        }
    });
    connect(m_model, &QAbstractItemModel::dataChanged, this, [this](const QModelIndex &first, const QModelIndex &last) {
        if (first.parent().isValid()) {
            markDirty(first.parent().row(), first.parent().row());
        } else {
            markDirty(first.row(), last.row());
        }
    });
    connect(m_model, &QObject::destroyed, this, [this] {
        m_model = nullptr;
    });
}

void AddressBook::markDirty(int first, int last)
{
    if (!isReading()) {
        return;
    }
    for (int row = first; row <= last && row < int(m_people.size()); ++row) {
        m_people[size_t(row)]->dirty = true;
    }
    m_next = std::min(m_next, first);
    // Also when name and numbers stay: it may be the picture.
    m_announce = true;
    schedule();
}

void AddressBook::markAll()
{
    if (!isReading()) {
        return;
    }
    const size_t rows = size_t(m_model->rowCount());
    for (size_t row = rows; row < m_people.size(); ++row) {
        removeNumbers(m_people[row].get());
    }
    m_people.resize(rows);
    for (auto &person : m_people) {
        if (!person) {
            person = std::make_unique<Person>();
        }
        person->dirty = true;
    }
    m_next = 0;
    m_announce = true;
    schedule();
}

void AddressBook::schedule()
{
    if (!m_timer.isActive()) {
        m_timer.start(m_loaded ? GatherMs : 0);
    }
}

void AddressBook::readSome()
{
    if (m_enabled && !m_started) {
        start();
        return;
    }
    if (!isReading()) {
        return;
    }
    QElapsedTimer piece;
    piece.start();
    for (; m_next < int(m_people.size()); ++m_next) {
        if (!m_people[size_t(m_next)]->dirty) {
            continue;
        }
        if (piece.elapsed() >= PieceMs) {
            m_timer.start(0);
            return;
        }
        read(m_next);
    }
    m_loaded = true;
    if (std::exchange(m_announce, false)) {
        qCDebug(lcContacts) << "address book has" << m_byNumber.size() << "numbers";
        Q_EMIT changed();
    }
}

void AddressBook::read(int row)
{
    Person *person = m_people[size_t(row)].get();
    person->dirty = false;
    person->photo = Person::Photo::Unknown;
    const QModelIndex idx = m_model->index(row, 0);
    QStringList raw = toStrings(idx.data(PhoneNumberRole));
#if SIGMO_HAVE_KPEOPLE
    if (auto *people = qobject_cast<KPeople::PersonsModel *>(m_model)) {
        raw += toStrings(people->contactCustomProperty(idx, KPeople::AbstractContact::AllPhoneNumbersProperty));
        // The first number is usually among all numbers.
        raw.removeDuplicates();
    }
#endif
    QStringList numbers;
    for (const QString &r : std::as_const(raw)) {
        const QString e164 = PhoneNumbers::toE164(r, m_defaultCallingCode);
        if (!e164.isEmpty() && !numbers.contains(e164)) {
            numbers.append(e164);
        }
    }
    const QString name = numbers.isEmpty() ? QString() : idx.data(FormattedNameRole).toString();
    const QString uri = numbers.isEmpty() ? QString() : idx.data(PersonUriRole).toString();
    numbers.sort();
    if (numbers == person->numbers && name == person->name && uri == person->uri) {
        return;
    }
    if (numbers != person->numbers) {
        removeNumbers(person);
        person->numbers = numbers;
        addNumbers(person);
    }
    if (name != person->name || !person->sortKey) {
        person->sortKey = m_collator.sortKey(name);
    }
    person->name = name;
    person->uri = uri;
    forgetSorted();
}

void AddressBook::addNumbers(Person *person)
{
    for (const QString &number : std::as_const(person->numbers)) {
        if (m_byNumber.contains(number)) {
            m_sameNumber.insert(number, person);
        } else {
            m_byNumber.insert(number, person);
        }
    }
}

void AddressBook::removeNumbers(Person *person)
{
    for (const QString &number : std::as_const(person->numbers)) {
        if (m_byNumber.value(number) != person) {
            m_sameNumber.remove(number, person);
        } else if (Person *other = m_sameNumber.take(number)) {
            m_byNumber.insert(number, other);
        } else {
            m_byNumber.remove(number);
        }
    }
    if (!person->numbers.isEmpty()) {
        person->numbers.clear();
        forgetSorted();
    }
}

void AddressBook::forgetSorted()
{
    m_sorted.reset();
    m_found.reset();
}

QString AddressBook::nameFor(const QString &e164) const
{
    prepare();
    const Person *person = m_byNumber.value(e164);
    return person ? person->name : QString();
}

QVariant AddressBook::photoData(int row) const
{
    const QModelIndex idx = m_model->index(row, 0);
#if SIGMO_HAVE_KPEOPLE
    // PhotoRole answers with a placeholder picture for people without one.
    if (auto *people = qobject_cast<KPeople::PersonsModel *>(m_model)) {
        return people->contactCustomProperty(idx, KPeople::AbstractContact::PictureProperty);
    }
#endif
    return idx.data(PhotoRole);
}

QImage AddressBook::photoImage(const QString &e164) const
{
    prepare();
    Person *person = m_byNumber.value(e164);
    if (!person || !m_model || person->photo == Person::Photo::None) {
        return {};
    }
    const auto it = std::ranges::find(m_people, person, &std::unique_ptr<Person>::get);
    const int row = int(it - m_people.begin());
    // A row that waits to be read may belong to somebody else by now.
    if (person->dirty && m_model->index(row, 0).data(PersonUriRole).toString() != person->uri) {
        return {};
    }
    const QVariant v = photoData(row);
    QImage image;
    if (v.typeId() == QMetaType::QImage) {
        image = v.value<QImage>();
    } else if (v.typeId() == QMetaType::QPixmap) {
        image = v.value<QPixmap>().toImage();
    } else if (v.typeId() == QMetaType::QUrl && v.toUrl().isLocalFile()) {
        image = QImage(v.toUrl().toLocalFile());
    }
    person->photo = image.isNull() ? Person::Photo::None : Person::Photo::Present;
    return image;
}

bool AddressBook::hasPhoto(const QString &e164) const
{
    // Looking means loading the picture: remembered, so ask for people on screen only.
    const Person *person = m_byNumber.value(e164);
    return person && person->photo == Person::Photo::Present ? true : !photoImage(e164).isNull();
}

QList<AddressBook::Entry> AddressBook::entries(const QString &filter, const QSet<QString> &skip) const
{
    prepare();
    if (!m_sorted) {
        std::vector<const Person *> order;
        order.reserve(m_people.size());
        for (const auto &person : m_people) {
            if (!person->numbers.isEmpty()) {
                order.push_back(person.get());
            }
        }
        std::ranges::sort(order, [](const Person *a, const Person *b) {
            const int c = a == b ? 0 : a->sortKey->compare(*b->sortKey);
            return c != 0 ? c < 0 : a->numbers.first() < b->numbers.first();
        });
        QList<Entry> sorted;
        sorted.reserve(m_byNumber.size());
        for (const Person *person : order) {
            for (const QString &number : person->numbers) {
                if (m_sameNumber.isEmpty() || m_byNumber.value(number) == person) {
                    sorted.append({person->name, number, person->uri});
                }
            }
        }
        m_sorted = sorted;
        m_found.reset();
    }
    const QString text = filter.trimmed();
    if (text.isEmpty() && skip.isEmpty()) {
        return *m_sorted;
    }
    if (m_found && text == m_foundFilter && skip == m_foundSkip) {
        return *m_found;
    }
    // Digits count from the third on (matchesDigits): only then, or without any, the previous answer has all hits.
    const QString digits = PhoneNumbers::filterDigits(text);
    const bool narrow = m_found && skip == m_foundSkip && text.startsWith(m_foundFilter)
        && (digits.isEmpty() || m_foundFilter.isEmpty() || !PhoneNumbers::filterDigits(m_foundFilter).isEmpty());
    const QList<Entry> source = narrow ? *m_found : *m_sorted;
    QList<Entry> found;
    for (const Entry &e : source) {
        if ((narrow || !skip.contains(e.number))
            && (text.isEmpty() || e.name.contains(text, Qt::CaseInsensitive) || (!digits.isEmpty() && e.number.contains(digits)))) {
            found.append(e);
        }
    }
    m_found = found;
    m_foundFilter = text;
    m_foundSkip = skip;
    return found;
}

int AddressBook::size() const
{
    prepare();
    return int(m_byNumber.size());
}

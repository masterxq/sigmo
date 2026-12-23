// SPDX-License-Identifier: AGPL-3.0-or-later
#include "ContactDirectory.h"

#include "AddressBook.h"
#include "PhoneNumbers.h"
#include "Settings.h"
#include "bridge/CoreBackend.h"
#include "log/LogCategories.h"

#include <KLocalizedString>
#include <QJsonArray>
#include <QRegularExpression>
#include <QTimer>

using namespace Qt::StringLiterals;

ContactDirectory::ContactDirectory(CoreBackend *core, AddressBook *book, QObject *parent)
    : QObject(parent)
    , m_core(core)
{
    if (m_core) {
        connect(m_core, &CoreBackend::event, this, &ContactDirectory::onCoreEvent);
    }
    setAddressBook(book);
    reload();
}

void ContactDirectory::setAddressBook(AddressBook *book)
{
    if (m_book == book) {
        return;
    }
    if (m_book) {
        disconnect(m_book, nullptr, this, nullptr);
    }
    m_book = book;
    if (m_book) {
        connect(m_book, &AddressBook::changed, this, &ContactDirectory::onPhoneBookChanged);
        connect(m_book, &AddressBook::enabledChanged, this, &ContactDirectory::onPhoneBookChanged);
        connect(m_book, &QObject::destroyed, this, &ContactDirectory::onPhoneBookChanged);
        m_book->setDefaultCallingCode(defaultCallingCode());
    }
    onPhoneBookChanged();
}

AddressBook *ContactDirectory::addressBook() const
{
    return m_book;
}

void ContactDirectory::onCoreEvent(const QString &type, const QJsonObject &payload)
{
    if (type == "contacts_changed"_L1) {
        // A full query that resets every contact list: profile fetches after linking announce one contact each, so
        // changes are gathered for a moment instead of reloading once per profile.
        if (!m_reloadPending) {
            m_reloadPending = true;
            QTimer::singleShot(500, this, &ContactDirectory::reload);
        }
    } else if (type == "account_state"_L1) {
        // Also while the device is unlinked (its chats stay readable) and after the account was removed.
        reload();
    }
}

// With an account names are needed at any time, also for a notification without a window: read before the first one.
void ContactDirectory::prepareBook()
{
    if (m_book && m_registered) {
        m_book->prepare();
    }
}

void ContactDirectory::onPhoneBookChanged()
{
    ++m_generation;
    prepareBook();
    Q_EMIT changed();
}

void ContactDirectory::reload()
{
    m_reloadPending = false;
    QList<Contact> list;
    QHash<QString, int> index;
    if (m_core) {
        // The own number as well: the account may have been registered before this object existed.
        const QJsonObject account = m_core->query(QJsonObject{{u"q"_s, u"account"_s}}).toObject();
        setOwnNumber(account.value(u"number").toString());
        m_registered = account.value(u"state").toString() == "registered"_L1;
        prepareBook();
        const QJsonArray contacts = m_core->query(QJsonObject{{u"q"_s, u"contacts"_s}}).toArray();
        list.reserve(contacts.size());
        for (const QJsonValue &v : contacts) {
            const QJsonObject o = v.toObject();
            Contact c{o.value(u"aci").toString(),      o.value(u"name").toString(),  o.value(u"number").toString(),
                      o.value(u"username").toString(), o.value(u"avatar").toString(), o.value(u"about").toString(),
                      o.value(u"about_emoji").toString(), o.value(u"blocked").toBool()};
            if (c.aci.isEmpty()) {
                continue;
            }
            index.insert(c.aci, int(list.size()));
            list.append(c);
        }
    }
    m_list = list;
    m_byAci = index;
    qCDebug(lcContacts) << "contacts loaded:" << m_list.size();
    Q_EMIT changed();
}

QList<ContactDirectory::Contact> ContactDirectory::contacts() const
{
    return m_list;
}

ContactDirectory::Contact ContactDirectory::contact(const QString &aci) const
{
    const auto it = m_byAci.constFind(aci);
    return it == m_byAci.cend() ? Contact{} : m_list.at(*it);
}

bool ContactDirectory::looksLikeUuid(const QString &s)
{
    static const QRegularExpression uuid(u"^(PNI:)?[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"_s);
    return s.size() >= 36 && uuid.match(s).hasMatch();
}

QString ContactDirectory::displayName(const QString &aci, const QString &coreName) const
{
    const Contact c = contact(aci);
    const QString book = phoneBookName(c.number);
    if (!book.isEmpty()) {
        return book;
    }
    static const QRegularExpression e164(u"^\\+[0-9]{6,15}$"_s);
    if (!coreName.isEmpty() && e164.match(coreName).hasMatch()) {
        return PhoneNumbers::format(coreName);
    }
    if (!coreName.isEmpty() && !looksLikeUuid(coreName)) {
        return coreName;
    }
    if (!c.name.isEmpty() && !looksLikeUuid(c.name)) {
        return c.name.startsWith(u'+') ? PhoneNumbers::format(c.name) : c.name;
    }
    if (!c.number.isEmpty()) {
        return PhoneNumbers::format(c.number);
    }
    if (!c.username.isEmpty()) {
        return u'@' + c.username;
    }
    return i18nc("contact without name or number", "Unknown");
}

QString ContactDirectory::avatar(const QString &aci, const QString &coreAvatar) const
{
    if (!coreAvatar.isEmpty()) {
        return coreAvatar;
    }
    const Contact c = contact(aci);
    if (!c.avatar.isEmpty()) {
        return c.avatar;
    }
    return phoneBookPhotoUrl(c.number);
}

QString ContactDirectory::threadTitle(const QString &thread, const QString &coreTitle) const
{
    if (thread == "n:self"_L1) {
        return i18nc("chat with oneself", "Note to Self");
    }
    if (thread.startsWith("c:"_L1)) {
        return displayName(thread.mid(2), coreTitle);
    }
    return coreTitle;
}

bool ContactDirectory::phoneBookActive() const
{
    return m_book && m_book->isEnabled();
}

QString ContactDirectory::phoneBookName(const QString &e164) const
{
    return e164.isEmpty() || !phoneBookActive() ? QString() : m_book->nameFor(e164);
}

QString ContactDirectory::phoneBookPhotoUrl(const QString &e164) const
{
    if (e164.isEmpty() || !phoneBookActive() || !m_book->hasPhoto(e164)) {
        return {};
    }
    return u"image://sigmo-phonebook/%1/%2"_s.arg(e164).arg(m_generation);
}

QImage ContactDirectory::phoneBookImage(const QString &e164) const
{
    return e164.isEmpty() || !phoneBookActive() ? QImage() : m_book->photoImage(e164);
}

QList<QVariantMap> ContactDirectory::phoneBookEntries(const QString &filter, bool skipSignal) const
{
    QList<QVariantMap> rows;
    if (!phoneBookActive()) {
        return rows;
    }
    QSet<QString> skip;
    if (skipSignal) {
        skip = signalNumbers();
    } else if (!m_ownNumber.isEmpty()) {
        skip.insert(m_ownNumber);
    }
    const QList<AddressBook::Entry> found = m_book->entries(filter, skip);
    rows.reserve(found.size());
    for (const AddressBook::Entry &e : found) {
        rows.append(QVariantMap{{u"name"_s, e.name}, {u"number"_s, e.number}, {u"uri"_s, e.personUri}});
    }
    return rows;
}

QSet<QString> ContactDirectory::signalNumbers() const
{
    QSet<QString> numbers;
    for (const Contact &c : m_list) {
        if (!c.number.isEmpty()) {
            numbers.insert(c.number);
        }
    }
    if (!m_ownNumber.isEmpty()) {
        numbers.insert(m_ownNumber);
    }
    return numbers;
}

void ContactDirectory::followSettings(Settings *settings)
{
    const auto apply = [this, settings] {
        if (m_book) {
            m_book->setEnabled(settings->addressBookEnabled());
        }
        setConfiguredCallingCode(settings->defaultCallingCode());
    };
    connect(settings, &Settings::addressBookEnabledChanged, this, apply);
    connect(settings, &Settings::defaultCallingCodeChanged, this, apply);
    apply();
}

void ContactDirectory::setConfiguredCallingCode(const QString &code)
{
    if (code == m_configuredCode) {
        return;
    }
    m_configuredCode = code;
    if (m_book) {
        m_book->setDefaultCallingCode(defaultCallingCode());
    }
}

void ContactDirectory::setOwnNumber(const QString &e164)
{
    if (e164.isEmpty() || e164 == m_ownNumber) {
        return;
    }
    m_ownNumber = e164;
    if (m_book) {
        m_book->setDefaultCallingCode(defaultCallingCode());
    }
}

QString ContactDirectory::defaultCallingCode() const
{
    if (!m_configuredCode.isEmpty()) {
        return m_configuredCode;
    }
    const QString own = PhoneNumbers::callingCode(m_ownNumber);
    return own.isEmpty() ? PhoneNumbers::localeCallingCode() : own;
}

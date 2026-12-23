// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QHash>
#include <QImage>
#include <QJsonObject>
#include <QObject>
#include <QPointer>
#include <QSet>
#include <QVariantMap>

class AddressBook;
class CoreBackend;
class Settings;

// The one place that knows people: the core's contacts (query "contacts", reloaded on contacts_changed and when the
// account becomes ready) and the phone book (AddressBook, optional). Everything that shows a name or picture for an
// ACI asks here: SigmoApi and the models, the notifications. Also holds the default calling code for numbers typed
// without one (setting, else the own number's, else the locale's).
class ContactDirectory : public QObject
{
    Q_OBJECT
public:
    struct Contact {
        QString aci;
        QString name; // as the core has it (address book of the primary, profile name, number)
        QString number; // E.164 or empty
        QString username;
        QString avatar; // local path or empty
        QString about; // profile "about" text and its emoji, empty when unknown
        QString aboutEmoji;
        bool blocked = false;
        bool isEmpty() const { return aci.isEmpty(); }
    };

    // core and book may be null; neither is owned.
    explicit ContactDirectory(CoreBackend *core, AddressBook *book = nullptr, QObject *parent = nullptr);

    void setAddressBook(AddressBook *book);
    AddressBook *addressBook() const;
    // Applies the contact settings now and on every change: phone book on or off, configured calling code.
    void followSettings(Settings *settings);

    // Contacts of the core, as delivered (sorted by name).
    QList<Contact> contacts() const;
    Contact contact(const QString &aci) const;

    // Display name: phone book name for the contact's number, then coreName (what the core put into the object at
    // hand, unless it is only an ACI; a phone number is formatted), then the contact's name, number or user name,
    // else "Unknown".
    QString displayName(const QString &aci, const QString &coreName = {}) const;
    // Picture: the Signal picture (coreAvatar, else the contact's), else the phone book photo as image:// URL.
    QString avatar(const QString &aci, const QString &coreAvatar = {}) const;
    // Title for a thread id with the core's title: contacts resolved as above, the note to self translated.
    QString threadTitle(const QString &thread, const QString &coreTitle) const;

    // Phone book (empty while disabled).
    bool phoneBookActive() const;
    QString phoneBookName(const QString &e164) const;
    // "image://sigmo-phonebook/<e164>/<generation>" when the phone book has a photo for the number, else "".
    QString phoneBookPhotoUrl(const QString &e164) const;
    QImage phoneBookImage(const QString &e164) const;
    // [{name, number, uri}] sorted by name, without numbers of Signal contacts when skipSignal is set.
    QList<QVariantMap> phoneBookEntries(const QString &filter, bool skipSignal) const;
    // Numbers of all Signal contacts and the own one.
    QSet<QString> signalNumbers() const;

    // Calling code for numbers without one: the configured one, else the own number's, else the locale's.
    void setConfiguredCallingCode(const QString &code);
    void setOwnNumber(const QString &e164);
    QString defaultCallingCode() const;

    static bool looksLikeUuid(const QString &s);

public Q_SLOTS:
    void reload();

Q_SIGNALS:
    // Contacts or phone book changed: names and pictures may differ.
    void changed();

private:
    void onCoreEvent(const QString &type, const QJsonObject &payload);
    void onPhoneBookChanged();
    void prepareBook();

    QPointer<CoreBackend> m_core;
    QPointer<AddressBook> m_book;
    QList<Contact> m_list;
    QHash<QString, int> m_byAci;
    QString m_configuredCode;
    QString m_ownNumber;
    int m_generation = 0;
    bool m_registered = false;
    bool m_reloadPending = false;
};

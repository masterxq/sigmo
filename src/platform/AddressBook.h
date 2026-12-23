// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QCollator>
#include <QHash>
#include <QImage>
#include <QObject>
#include <QSet>
#include <QStringList>
#include <QTimer>

#include <memory>
#include <optional>
#include <vector>

class QAbstractItemModel;

// Read-only phone book lookup (KPeople, e.g. plasma-phonebook contacts) by E.164 number. Nothing is read until
// setEnabled(true), which the UI must only call after the user agreed in the settings, and then not before the first
// look-up (or prepare()). Built without KPeople the class exists but stays empty (isSupported() false).
//
// Made for thousands of people: KPeople may only be used in the main thread, so people are read there in pieces of a
// few milliseconds, and a change reads only the people it concerns. Until everything is read, look-ups answer with
// what is there; changed() tells when it is complete.
class AddressBook : public QObject
{
    Q_OBJECT

public:
    // One phone number of a person; a person with several numbers gives several entries.
    struct Entry {
        QString name;
        QString number; // E.164
        QString personUri;
    };

    explicit AddressBook(QObject *parent = nullptr);
    ~AddressBook() override;

    static bool isSupported();
    bool isEnabled() const;

    // "+49"; used for numbers stored without country code. Empty: such numbers are skipped.
    void setDefaultCallingCode(const QString &code);
    QString defaultCallingCode() const;

    // Starts reading when enabled, without waiting for the first look-up.
    void prepare() const;

    QString nameFor(const QString &e164) const;
    // Picture of the person with this number; null without one (generic icons do not count). GUI thread only.
    QImage photoImage(const QString &e164) const;
    bool hasPhoto(const QString &e164) const;
    int size() const;

    // All numbers, sorted by name (locale aware), those of a person together. With a filter only those whose name contains it or
    // whose number contains its digits (PhoneNumbers::matchesDigits); without the numbers in skip. Typing on narrows
    // the previous answer.
    QList<Entry> entries(const QString &filter = {}, const QSet<QString> &skip = {}) const;

    // Uses the given model (PersonsModel roles) instead of creating a KPeople::PersonsModel; for tests.
    void setSourceModel(QAbstractItemModel *model);

public Q_SLOTS:
    void setEnabled(bool enabled);

Q_SIGNALS:
    void enabledChanged(bool enabled);
    // Contents changed (gathered); cached names should be looked up again.
    void changed();

private:
    struct Person {
        enum class Photo { Unknown, None, Present };
        QString name;
        QString uri;
        QStringList numbers; // E.164, sorted, without duplicates
        std::optional<QCollatorSortKey> sortKey;
        Photo photo = Photo::Unknown;
        // To be read (again); keeps its old values until then.
        bool dirty = true;
    };

    void start();
    void stop();
    void attach(QAbstractItemModel *model);
    bool isReading() const { return m_enabled && m_started && m_model; }
    // Rows of the model that have to be read; reading goes on from the first of them.
    void markDirty(int first, int last);
    void markAll();
    void schedule();
    void readSome();
    void read(int row);
    void addNumbers(Person *person);
    void removeNumbers(Person *person);
    void forgetSorted();
    QVariant photoData(int row) const;

    bool m_enabled = false;
    bool m_started = false;
    // All people were read once; later changes are gathered a little.
    bool m_loaded = false;
    // Something changed since the last changed().
    bool m_announce = false;
    QString m_defaultCallingCode;
    QAbstractItemModel *m_model = nullptr;
    std::unique_ptr<QAbstractItemModel> m_ownedModel;
    QTimer m_timer;
    QCollator m_collator;

    // One per row of the model.
    std::vector<std::unique_ptr<Person>> m_people;
    // No person before this row is dirty.
    int m_next = 0;
    QHash<QString, Person *> m_byNumber;
    // Further people with a number that is in m_byNumber already.
    QMultiHash<QString, Person *> m_sameNumber;

    // Entries in order, made when first asked for after a change, and the last answer of entries().
    mutable std::optional<QList<Entry>> m_sorted;
    mutable std::optional<QList<Entry>> m_found;
    mutable QString m_foundFilter;
    mutable QSet<QString> m_foundSkip;
};

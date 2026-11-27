// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QHash>
#include <QImage>
#include <QObject>
#include <QUrl>

#include <memory>

class QAbstractItemModel;

// Read-only phone book lookup (KPeople, e.g. plasma-phonebook contacts) by E.164 number. Nothing is read until
// setEnabled(true), which the UI must only call after the user agreed in the settings. Built without KPeople the
// class exists but stays empty (isSupported() false).
class AddressBook : public QObject
{
    Q_OBJECT

public:
    struct Contact {
        QString name;
        QString personUri;
    };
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

    QString nameFor(const QString &e164) const;
    // Picture of the person with this number; null without one (generic icons do not count). GUI thread only.
    QImage photoImage(const QString &e164) const;
    bool hasPhoto(const QString &e164) const;
    int size() const;

    // All numbers, sorted by name (locale aware), then number.
    QList<Entry> entries() const;

    // Uses the given model (PersonsModel roles) instead of creating a KPeople::PersonsModel; for tests.
    void setSourceModel(QAbstractItemModel *model);

public Q_SLOTS:
    void setEnabled(bool enabled);

Q_SIGNALS:
    void enabledChanged(bool enabled);
    // Contents changed; cached names should be looked up again.
    void changed();

private:
    void rebuild();
    void scheduleRebuild();
    void attach(QAbstractItemModel *model);

    bool m_enabled = false;
    bool m_rebuildPending = false;
    QString m_defaultCallingCode;
    QAbstractItemModel *m_model = nullptr;
    std::unique_ptr<QAbstractItemModel> m_ownedModel;
    QHash<QString, int> m_index; // E.164 -> row
    QHash<QString, Contact> m_contacts;
};

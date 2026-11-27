// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

class QAbstractItemModel;
class QObject;
class QString;

// Sample phone book in the shape of KPeople::PersonsModel (display name, photo as QImage in DecorationRole,
// person URI in UserRole, phone numbers in UserRole + 4), for AddressBook::setSourceModel(). Matches MockCore:
// some entries rename Signal contacts or give them a photo, others are not on Signal (numbers with "404" are
// reported as not found by contact_lookup).
namespace DemoPhoneBook
{
// Photos are written to imageDir (created if needed).
QAbstractItemModel *create(const QString &imageDir, QObject *parent);
}

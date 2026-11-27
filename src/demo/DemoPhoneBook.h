// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

class QAbstractItemModel;
class QObject;

// Sample phone book in the shape of KPeople::PersonsModel (display name, photo as QImage in DecorationRole,
// person URI in UserRole, phone numbers in UserRole + 4), for AddressBook::setSourceModel(). Matches the sample data
// of the core's demo mode: some entries rename Signal contacts or give them a photo, others are not on Signal
// (numbers with "404" are reported as not found by contact_lookup).
namespace DemoPhoneBook
{
QAbstractItemModel *create(QObject *parent);
}

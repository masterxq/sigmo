// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QList>
#include <QString>

// Phone numbers for the whole program: normalising to E.164, calling codes, display format, matching typed digits,
// the list of countries for number entry. No validation of number plans.
namespace PhoneNumbers
{
// Country calling code of an E.164 number ("+4915112345678" -> "+49"); empty if not E.164.
QString callingCode(const QString &e164);

// Normalises a number as typed (in an address book, a search field, the new chat page) to E.164:
//   "+49 151 1234-5678" -> "+4915112345678", "0049 151 ..." -> "+49151...", "0151 ..." with default "+49" ->
//   "+49151...". Returns an empty string when no country can be determined or the result is implausible.
// defaultCallingCode is like "+49"; trunk prefix "0" is dropped for national numbers.
QString toE164(const QString &raw, const QString &defaultCallingCode);

// Light grouping for reading ("+49 151 23456789"); other text is returned unchanged.
QString format(const QString &e164);

// Whether the typed text looks like a phone number rather than a name or user name.
bool looksLikeNumber(const QString &text);

// The digits of a typed filter as they occur in E.164 numbers (without the trunk "0"); empty below three digits.
QString filterDigits(const QString &filter);
// Whether number (E.164) contains the digits typed in filter ("0151 23", "+49151"); needs at least three digits.
bool matchesDigits(const QString &number, const QString &filter);

struct Country {
    QString iso; // "DE"
    QString code; // "+49"
    QString name; // in the current locale
};
// Countries with their main calling code, sorted by name; the country of the system locale first.
QList<Country> countries();
// Calling code of the country of the system locale; empty if unknown.
QString localeCallingCode();
}

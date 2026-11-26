// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QString>

// Minimal E.164 handling for matching address book entries; no validation of number plans.
namespace PhoneNumbers
{
// Country calling code of an E.164 number ("+4915112345678" -> "+49"); empty if not E.164.
QString callingCode(const QString &e164);

// Normalises a number as typed in an address book to E.164:
//   "+49 151 1234-5678" -> "+4915112345678", "0049 151 ..." -> "+49151...", "0151 ..." with default "+49" ->
//   "+49151...". Returns an empty string when no country can be determined or the result is implausible.
// defaultCallingCode is like "+49"; trunk prefix "0" is dropped for national numbers.
QString toE164(const QString &raw, const QString &defaultCallingCode);
}

// SPDX-License-Identifier: AGPL-3.0-or-later
#include "PhoneNumbers.h"

#include <algorithm>
#include <array>

using namespace Qt::StringLiterals;

namespace
{
// Calling codes are prefix-free (ITU-T E.164 assignments): 1 and 7 have one digit, the codes below two, all others
// three.
constexpr std::array<int, 44> TwoDigitCodes = {20, 27, 30, 31, 32, 33, 34, 36, 39, 40, 41, 43, 44, 45, 46,
                                               47, 48, 49, 51, 52, 53, 54, 55, 56, 57, 58, 60, 61, 62, 63,
                                               64, 65, 66, 81, 82, 84, 86, 90, 91, 92, 93, 94, 95, 98};

QString digitsOnly(const QString &s)
{
    QString out;
    out.reserve(s.size());
    for (QChar c : s) {
        if (c.isDigit()) {
            out.append(QChar(u'0' + c.digitValue()));
        }
    }
    return out;
}

bool plausible(const QString &e164)
{
    // "+" and 8..15 digits; the shortest real numbers are 7 to 8 digits including the country code.
    const qsizetype digits = e164.size() - 1;
    return e164.startsWith(u'+') && digits >= 8 && digits <= 15 && e164.at(1) != u'0';
}
}

QString PhoneNumbers::callingCode(const QString &e164)
{
    if (!e164.startsWith(u'+') || e164.size() < 2) {
        return {};
    }
    const QString digits = digitsOnly(e164);
    if (digits.isEmpty() || digits.front() == u'0') {
        return {};
    }
    if (digits.front() == u'1' || digits.front() == u'7') {
        return u"+"_s + digits.left(1);
    }
    if (digits.size() >= 2 && std::ranges::find(TwoDigitCodes, digits.left(2).toInt()) != TwoDigitCodes.end()) {
        return u"+"_s + digits.left(2);
    }
    return digits.size() >= 3 ? u"+"_s + digits.left(3) : QString();
}

QString PhoneNumbers::toE164(const QString &raw, const QString &defaultCallingCode)
{
    const QString trimmed = raw.trimmed();
    if (trimmed.isEmpty()) {
        return {};
    }
    // Drop extensions and anything after a separator commonly used for them.
    QString number = trimmed;
    for (const auto &sep : {u";"_s, u","_s, u"ext"_s, u"x"_s}) {
        const qsizetype i = number.indexOf(sep, 0, Qt::CaseInsensitive);
        if (i > 0) {
            number.truncate(i);
        }
    }
    const QString digits = digitsOnly(number);
    if (digits.isEmpty()) {
        return {};
    }

    QString result;
    if (number.trimmed().startsWith(u'+')) {
        result = u"+"_s + digits;
    } else if (digits.startsWith("00"_L1)) {
        result = u"+"_s + digits.mid(2);
    } else {
        const QString cc = digitsOnly(defaultCallingCode);
        if (cc.isEmpty()) {
            return {};
        }
        // National format: a single trunk "0" is dropped (most of Europe); numbers without one are taken as is.
        const QString national = digits.startsWith(u'0') ? digits.mid(1) : digits;
        result = u"+"_s + cc + national;
    }
    return plausible(result) ? result : QString();
}

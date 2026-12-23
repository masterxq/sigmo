// SPDX-License-Identifier: AGPL-3.0-or-later
#include "PhoneNumbers.h"

#include <QLocale>
#include <QRegularExpression>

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

struct CountryCode {
    const char *iso;
    const char *code;
};

// Main calling code per country; countries sharing +1 or +7 are listed with the shared code.
constexpr CountryCode Countries[] = {
    {"AD", "+376"}, {"AE", "+971"}, {"AF", "+93"},  {"AL", "+355"}, {"AM", "+374"}, {"AO", "+244"}, {"AR", "+54"},
    {"AT", "+43"},  {"AU", "+61"},  {"AZ", "+994"}, {"BA", "+387"}, {"BD", "+880"}, {"BE", "+32"},  {"BG", "+359"},
    {"BH", "+973"}, {"BO", "+591"}, {"BR", "+55"},  {"BY", "+375"}, {"CA", "+1"},   {"CH", "+41"},  {"CL", "+56"},
    {"CM", "+237"}, {"CN", "+86"},  {"CO", "+57"},  {"CR", "+506"}, {"CU", "+53"},  {"CY", "+357"}, {"CZ", "+420"},
    {"DE", "+49"},  {"DK", "+45"},  {"DO", "+1"},   {"DZ", "+213"}, {"EC", "+593"}, {"EE", "+372"}, {"EG", "+20"},
    {"ES", "+34"},  {"ET", "+251"}, {"FI", "+358"}, {"FR", "+33"},  {"GB", "+44"},  {"GE", "+995"}, {"GH", "+233"},
    {"GR", "+30"},  {"GT", "+502"}, {"HK", "+852"}, {"HR", "+385"}, {"HU", "+36"},  {"ID", "+62"},  {"IE", "+353"},
    {"IL", "+972"}, {"IN", "+91"},  {"IQ", "+964"}, {"IR", "+98"},  {"IS", "+354"}, {"IT", "+39"},  {"JO", "+962"},
    {"JP", "+81"},  {"KE", "+254"}, {"KG", "+996"}, {"KH", "+855"}, {"KR", "+82"},  {"KW", "+965"}, {"KZ", "+7"},
    {"LB", "+961"}, {"LI", "+423"}, {"LK", "+94"},  {"LT", "+370"}, {"LU", "+352"}, {"LV", "+371"}, {"MA", "+212"},
    {"MC", "+377"}, {"MD", "+373"}, {"ME", "+382"}, {"MK", "+389"}, {"MT", "+356"}, {"MX", "+52"},  {"MY", "+60"},
    {"NG", "+234"}, {"NL", "+31"},  {"NO", "+47"},  {"NP", "+977"}, {"NZ", "+64"},  {"OM", "+968"}, {"PA", "+507"},
    {"PE", "+51"},  {"PH", "+63"},  {"PK", "+92"},  {"PL", "+48"},  {"PT", "+351"}, {"PY", "+595"}, {"QA", "+974"},
    {"RO", "+40"},  {"RS", "+381"}, {"RU", "+7"},   {"SA", "+966"}, {"SE", "+46"},  {"SG", "+65"},  {"SI", "+386"},
    {"SK", "+421"}, {"SN", "+221"}, {"TH", "+66"},  {"TN", "+216"}, {"TR", "+90"},  {"TW", "+886"}, {"TZ", "+255"},
    {"UA", "+380"}, {"UG", "+256"}, {"US", "+1"},   {"UY", "+598"}, {"UZ", "+998"}, {"VE", "+58"},  {"VN", "+84"},
    {"ZA", "+27"},
};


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

QString PhoneNumbers::format(const QString &e164)
{
    const QString cc = callingCode(e164);
    if (cc.isEmpty() || e164.size() < 8 || !plausible(e164)) {
        return e164;
    }
    const QString rest = e164.mid(cc.size());
    return cc + u' ' + rest.left(3) + u' ' + rest.mid(3);
}

bool PhoneNumbers::looksLikeNumber(const QString &text)
{
    static const QRegularExpression phoneLike(u"^\\+?[0-9 ()/.-]+$"_s);
    const QString t = text.trimmed();
    return digitsOnly(t).size() >= 3 && phoneLike.match(t).hasMatch();
}

QString PhoneNumbers::filterDigits(const QString &filter)
{
    QString digits = digitsOnly(filter);
    // A typed trunk "0" is not part of the E.164 form.
    if (digits.startsWith(u'0')) {
        digits.remove(0, 1);
    }
    return digits.size() >= 3 ? digits : QString();
}

bool PhoneNumbers::matchesDigits(const QString &number, const QString &filter)
{
    const QString digits = filterDigits(filter);
    return !digits.isEmpty() && number.contains(digits);
}

QList<PhoneNumbers::Country> PhoneNumbers::countries()
{
    QList<Country> list;
    for (const auto &c : Countries) {
        const QString iso = QString::fromLatin1(c.iso);
        const auto territory = QLocale::codeToTerritory(iso);
        list.append({iso, QString::fromLatin1(c.code), territory == QLocale::AnyTerritory ? iso : QLocale::territoryToString(territory)});
    }
    std::sort(list.begin(), list.end(), [](const Country &a, const Country &b) {
        return QString::localeAwareCompare(a.name, b.name) < 0;
    });
    const QString own = QLocale::territoryToCode(QLocale().territory());
    const auto it = std::find_if(list.begin(), list.end(), [&own](const Country &c) {
        return c.iso == own;
    });
    if (it != list.end()) {
        const Country first = *it;
        list.erase(it);
        list.prepend(first);
    }
    return list;
}

QString PhoneNumbers::localeCallingCode()
{
    const QString own = QLocale::territoryToCode(QLocale().territory());
    for (const auto &c : Countries) {
        if (own == QLatin1String(c.iso)) {
            return QString::fromLatin1(c.code);
        }
    }
    return {};
}

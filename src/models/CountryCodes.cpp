// SPDX-License-Identifier: AGPL-3.0-or-later
// Country calling codes (ITU-T E.164 assignments) for the phone number field during registration.
#include "SigmoApi.h"

#include <QLocale>

#include <algorithm>

namespace
{
struct Country {
    const char *iso;
    const char *code;
};

// Main calling code per country; countries sharing +1 or +7 are listed with the shared code.
constexpr Country Countries[] = {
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

QString countryName(const QString &iso)
{
    const auto territory = QLocale::codeToTerritory(iso);
    return territory == QLocale::AnyTerritory ? iso : QLocale::territoryToString(territory);
}
}

QVariantList SigmoApi::countryCodes() const
{
    struct Entry {
        QString name, code, iso;
    };
    std::vector<Entry> entries;
    for (const auto &c : Countries)
        entries.push_back({countryName(QString::fromLatin1(c.iso)), QString::fromLatin1(c.code), QString::fromLatin1(c.iso)});
    std::sort(entries.begin(), entries.end(), [](const Entry &a, const Entry &b) {
        return QString::localeAwareCompare(a.name, b.name) < 0;
    });
    const QString own = QLocale::territoryToCode(QLocale().territory());
    QVariantList out;
    for (const auto &e : entries) {
        const QVariantMap m{{QStringLiteral("name"), e.name}, {QStringLiteral("code"), e.code}, {QStringLiteral("iso"), e.iso}};
        if (e.iso == own)
            out.prepend(m);
        else
            out.append(m);
    }
    return out;
}

QString SigmoApi::defaultCountryCode() const
{
    const QString own = QLocale::territoryToCode(QLocale().territory());
    for (const auto &c : Countries) {
        if (own == QLatin1String(c.iso))
            return QString::fromLatin1(c.code);
    }
    return QStringLiteral("+49");
}

QString SigmoApi::formatPhone(const QString &e164) const
{
    // Light grouping for readability ("+49 151 23456789"); exact national formats are out of scope.
    if (!e164.startsWith(QLatin1Char('+')) || e164.size() < 8)
        return e164;
    for (int len = 4; len >= 2; --len) {
        const QString prefix = e164.left(len);
        for (const auto &c : Countries) {
            if (prefix == QLatin1String(c.code)) {
                const QString rest = e164.mid(len);
                return prefix + QLatin1Char(' ') + rest.left(3) + QLatin1Char(' ') + rest.mid(3);
            }
        }
    }
    return e164;
}

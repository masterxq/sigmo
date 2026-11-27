// SPDX-License-Identifier: AGPL-3.0-or-later
#include "MockCore.h"

#include "MockImages.h"

#include <QDateTime>
#include <QFileInfo>
#include <QFile>
#include <QImage>
#include <QJsonDocument>
#include <QRandomGenerator>
#include <QTimer>
#include <QUuid>

using namespace Qt::StringLiterals;

namespace
{
qint64 nowMs()
{
    return QDateTime::currentMSecsSinceEpoch();
}

// Minutes ago, today.
qint64 ago(int minutes)
{
    return nowMs() - qint64(minutes) * 60000;
}

// A given time on a day in the past.
qint64 at(int daysAgo, int hour, int minute)
{
    return QDateTime(QDate::currentDate().addDays(-daysAgo), QTime(hour, minute)).toMSecsSinceEpoch();
}

QString fakeAci(int n)
{
    return u"%1-5e1f-4a2b-9c3d-%2"_s.arg(0x7a10c000 + n, 8, 16, QLatin1Char('0')).arg(0xa1b2c3d40000ll + n * 7919, 12, 16, QLatin1Char('0'));
}

QString hexId(int n)
{
    QString s;
    QRandomGenerator rng(n);
    for (int i = 0; i < 32; ++i)
        s += u"%1"_s.arg(rng.bounded(256), 2, 16, QLatin1Char('0'));
    return s;
}
}

MockCore::MockCore(StartState start, QObject *parent)
    : CoreBackend(parent)
    , m_state(start)
{
    m_selfAci = fakeAci(0);
    m_accountState = start == StartState::Registered ? u"registered"_s : u"unregistered"_s;
    m_simTimer = new QTimer(this);
    m_simTimer->setInterval(9000);
    connect(m_simTimer, &QTimer::timeout, this, &MockCore::simulateStep);
    populate();
}

MockCore::~MockCore() = default;

bool MockCore::stopCore()
{
    m_simTimer->stop();
    return true;
}

void MockCore::setSimulation(bool enabled)
{
    if (enabled)
        m_simTimer->start();
    else
        m_simTimer->stop();
}

// ---------------------------------------------------------------- sample data

QString MockCore::addContact(const QString &key, const QString &given, const QString &family, const QString &number,
                             const QString &avatar, const QString &username)
{
    Contact c;
    c.aci = fakeAci(int(m_contacts.size()) + 1);
    c.given = given;
    c.family = family;
    c.number = number;
    c.avatar = avatar;
    c.username = username;
    m_contacts.insert(c.aci, c);
    m_keys.insert(key, c.aci);
    return c.aci;
}

QJsonObject &MockCore::addThread(const QString &id, const QString &kind, const QString &title, const QString &avatar)
{
    m_threads.insert(id, QJsonObject{{u"id"_s, id}, {u"kind"_s, kind}, {u"title"_s, title}, {u"avatar"_s, avatar},
                                     {u"last_ts"_s, 0}, {u"last_snippet"_s, QString()}, {u"last_author"_s, QString()},
                                     {u"last_author_aci"_s, QString()},
                                     {u"unread"_s, 0}, {u"muted_until"_s, 0}, {u"archived"_s, false}, {u"draft"_s, QString()},
                                     {u"typing"_s, QJsonArray()}, {u"blocked"_s, false}, {u"left"_s, false},
                                     {u"member_count"_s, 0}});
    m_messages.insert(id, {});
    return m_threads[id];
}

QJsonObject &MockCore::addMessage(const QString &thread, const QString &author, qint64 ts, const QString &body)
{
    const bool outgoing = author == m_selfAci;
    QJsonObject m{{u"id"_s, m_nextId++},
                  {u"thread"_s, thread},
                  {u"author"_s, author},
                  {u"author_name"_s, outgoing ? QString() : nameOf(author)},
                  {u"outgoing"_s, outgoing},
                  {u"ts"_s, ts},
                  {u"ts_server"_s, ts + 300},
                  {u"status"_s, outgoing ? u"read"_s : u"received"_s},
                  {u"body"_s, body},
                  {u"edited"_s, false},
                  {u"deleted"_s, false},
                  {u"kind"_s, u"text"_s},
                  {u"quote"_s, QJsonValue::Null},
                  {u"reactions"_s, QJsonArray()},
                  {u"attachments"_s, QJsonArray()},
                  {u"expires_in"_s, 0}};
    auto &list = m_messages[thread];
    int pos = int(list.size());
    while (pos > 0 && list.at(pos - 1).value(u"ts"_s).toInteger() > ts)
        --pos;
    list.insert(pos, m);
    return list[pos];
}

QJsonObject &MockCore::addSystem(const QString &thread, qint64 ts, const QString &body, const QString &author)
{
    // Like the core: machine-readable body, author is who caused the change (outgoing when that was us).
    auto &m = addMessage(thread, author, ts, body);
    m.insert(u"kind"_s, u"system"_s);
    m.insert(u"status"_s, author == m_selfAci ? u"sent"_s : u"received"_s);
    if (author == m_selfAci)
        m.insert(u"author_name"_s, QString());
    return m;
}

QJsonObject MockCore::imageAttachment(const QString &file, const QString &thumb, int w, int h)
{
    return QJsonObject{{u"index"_s, 0}, {u"mime"_s, u"image/jpeg"_s}, {u"file"_s, file}, {u"thumb"_s, thumb},
                       {u"width"_s, w}, {u"height"_s, h}, {u"size"_s, QFileInfo(file).size()},
                       {u"name"_s, QFileInfo(file).fileName()}, {u"state"_s, u"ready"_s}};
}

void MockCore::react(QJsonObject &msg, const QString &emoji, const QStringList &authorAcis)
{
    QJsonArray reactions = msg.value(u"reactions"_s).toArray();
    QJsonArray authors;
    bool mine = false;
    for (const auto &a : authorAcis) {
        authors.append(nameOf(a));
        mine = mine || a == m_selfAci;
    }
    reactions.append(QJsonObject{{u"emoji"_s, emoji}, {u"count"_s, authors.size()}, {u"mine"_s, mine}, {u"authors"_s, authors}});
    msg.insert(u"reactions"_s, reactions);
}

void MockCore::quote(QJsonObject &msg, const QJsonObject &target)
{
    QString body = target.value(u"body"_s).toString();
    if (body.isEmpty() && !target.value(u"attachments"_s).toArray().isEmpty())
        body = u"Foto"_s;
    msg.insert(u"quote"_s, QJsonObject{{u"author"_s, target.value(u"author"_s)}, {u"author_name"_s, target.value(u"author_name"_s)},
                                       {u"ts"_s, target.value(u"ts"_s)}, {u"body"_s, body}});
}

void MockCore::populate()
{
    const QString dir = m_dir.path();
    auto av = [&](const QString &name, MockImages::Avatar kind, QColor a, QColor b, int seed) {
        const QString path = dir + u"/avatar-"_s + name + u".png"_s;
        MockImages::avatar(path, kind, a, b, seed);
        return path;
    };
    auto photo = [&](const QString &name, MockImages::Photo kind, int w, int h, int seed) {
        const QString path = dir + u"/"_s + name + u".jpg"_s;
        const QString thumb = dir + u"/"_s + name + u"-thumb.jpg"_s;
        MockImages::photo(path, kind, w, h, seed);
        QImage(path).scaledToWidth(480, Qt::SmoothTransformation).save(thumb, "JPG", 85);
        return imageAttachment(path, thumb, w, h);
    };

    m_avatar = av(u"self"_s, MockImages::Avatar::Portrait, QColor(0x5b, 0x8d, 0xd6), QColor(0x2a, 0x4a, 0x8a), 11);

    const QString mia = addContact(u"mia"_s, u"Mia"_s, u"Hoffmann"_s, u"+4915100000101"_s,
                                   av(u"mia"_s, MockImages::Avatar::Portrait, QColor(0xf2, 0xa6, 0x8a), QColor(0xc0, 0x5a, 0x6a), 3));
    const QString jonas = addContact(u"jonas"_s, u"Jonas"_s, u"Weber"_s, u"+4915100000102"_s,
                                     av(u"jonas"_s, MockImages::Avatar::Portrait, QColor(0x7f, 0xb7, 0xd9), QColor(0x2f, 0x5f, 0x7f), 8));
    const QString lena = addContact(u"lena"_s, u"Lena"_s, u"Fischer"_s, u"+4915100000103"_s,
                                    av(u"lena"_s, MockImages::Avatar::Bokeh, QColor(0x9b, 0x6b, 0xd6), QColor(0xe0, 0x7b, 0x9a), 21));
    const QString ben = addContact(u"ben"_s, u"Ben"_s, u"Schulz"_s, u"+4915100000104"_s);
    const QString clara = addContact(u"clara"_s, u"Clara"_s, u"Wagner"_s, u"+4915100000105"_s,
                                     av(u"clara"_s, MockImages::Avatar::Portrait, QColor(0xa8, 0xd5, 0x9a), QColor(0x3d, 0x7a, 0x55), 5));
    const QString david = addContact(u"david"_s, u"David"_s, u"Becker"_s, u"+4915100000106"_s);
    const QString emma = addContact(u"emma"_s, u"Emma"_s, u"Klein"_s, u"+4915100000107"_s,
                                    av(u"emma"_s, MockImages::Avatar::Leaf, QColor(0x5f, 0xb3, 0x8a), QColor(0x1f, 0x6a, 0x4a), 2));
    const QString finn = addContact(u"finn"_s, u"Finn"_s, u"Wolf"_s, QString(), QString(), u"finn.42"_s);
    const QString mama = addContact(u"mama"_s, u"Sabine"_s, u"Berger"_s, u"+4915100000109"_s,
                                    av(u"mama"_s, MockImages::Avatar::Portrait, QColor(0xf5, 0xd0, 0x8a), QColor(0xd0, 0x80, 0x40), 13));
    const QString papa = addContact(u"papa"_s, u"Thomas"_s, u"Berger"_s, u"+4915100000110"_s);
    const QString hanna = addContact(u"hanna"_s, u"Hanna"_s, u"Berger"_s, u"+4915100000111"_s,
                                     av(u"hanna"_s, MockImages::Avatar::Sun, QColor(0xff, 0xb3, 0x47), QColor(0xe8, 0x5d, 0x3f), 4));
    const QString paul = addContact(u"paul"_s, u"Paul"_s, u"Neumann"_s, u"+4915100000112"_s);
    const QString tobias = addContact(u"tobias"_s, u"Tobias"_s, u"Lang"_s, u"+4915100000113"_s);
    // Known by number only (no profile name yet), and one known only by its ACI.
    const QString kai = addContact(u"kai"_s, QString(), QString(), u"+4915100000114"_s);
    const QString ghost = addContact(u"ghost"_s, QString(), QString(), QString());
    m_contacts[tobias].blocked = true;
    m_contacts[mia].verified = true;
    const QString me = m_selfAci;

    // --- Mia: lively 1:1 chat with photo, quote, reactions, edit, unread
    {
        const QString t = u"c:"_s + mia;
        addThread(t, u"contact"_s, m_contacts[mia].name(), m_contacts[mia].avatar);
        addMessage(t, mia, at(2, 18, 2), u"Hast du am Wochenende schon was vor?"_s);
        addMessage(t, me, at(2, 18, 10), u"Samstag bin ich wandern, Sonntag noch frei"_s);
        auto &m3 = addMessage(t, mia, at(2, 18, 11), u"Dann Sonntag Brunch bei mir? 🥐"_s);
        react(m3, u"❤️"_s, {me});
        addMessage(t, me, at(2, 18, 15), u"Sehr gerne!"_s);
        addMessage(t, mia, at(1, 9, 40), u"Guten Morgen ☀️ Ich hab das Rezept für die Shakshuka gefunden"_s);
        auto &food = addMessage(t, mia, at(1, 9, 41), QString());
        food.insert(u"attachments"_s, QJsonArray{photo(u"food"_s, MockImages::Photo::Food, 1200, 900, 7)});
        react(food, u"😍"_s, {me});
        addMessage(t, me, at(1, 12, 5), u"Sieht super aus. Bringe frisches Brot mit"_s);
        auto &edit = addMessage(t, me, at(1, 12, 6), u"Und O-Saft, falls du keinen hast"_s);
        edit.insert(u"edited"_s, true);
        addMessage(t, mia, ago(95), u"Kommst du heute Abend noch zum Konzert im Park?"_s);
        // voice message from Mia (on the device) and one of mine; a sticker
        const QString v1 = dir + u"/voice-1.aac"_s;
        MockImages::voice(v1, 7400, 1);
        auto &voice = addMessage(t, mia, ago(94), QString());
        voice.insert(u"attachments"_s, QJsonArray{QJsonObject{{u"index"_s, 0}, {u"mime"_s, u"audio/aac"_s}, {u"file"_s, v1},
                                                              {u"thumb"_s, QString()}, {u"width"_s, 0}, {u"height"_s, 0},
                                                              {u"size"_s, QFileInfo(v1).size()}, {u"name"_s, QString()},
                                                              {u"caption"_s, QString()}, {u"sticker"_s, false},
                                                              {u"voice_note"_s, true}, {u"duration_ms"_s, 7400},
                                                              {u"state"_s, u"ready"_s}}});
        const QString v2 = dir + u"/voice-2.aac"_s;
        MockImages::voice(v2, 3100, 2);
        auto &voice2 = addMessage(t, me, ago(90), QString());
        voice2.insert(u"attachments"_s, QJsonArray{QJsonObject{{u"index"_s, 0}, {u"mime"_s, u"audio/aac"_s}, {u"file"_s, v2},
                                                               {u"thumb"_s, QString()}, {u"width"_s, 0}, {u"height"_s, 0},
                                                               {u"size"_s, QFileInfo(v2).size()}, {u"name"_s, QString()},
                                                               {u"caption"_s, QString()}, {u"sticker"_s, false},
                                                               {u"voice_note"_s, true}, {u"duration_ms"_s, 3100},
                                                               {u"state"_s, u"ready"_s}}});
        const QString st = MockImages::sticker(dir + u"/sticker-1"_s, QColor(0xff, 0xc8, 0x3d));
        auto &sticker = addMessage(t, mia, ago(89), QString());
        sticker.insert(u"attachments"_s, QJsonArray{QJsonObject{{u"index"_s, 0}, {u"mime"_s, st.endsWith(u".webp"_s) ? u"image/webp"_s : u"image/png"_s},
                                                                {u"file"_s, st}, {u"thumb"_s, QString()}, {u"width"_s, 512}, {u"height"_s, 512},
                                                                {u"size"_s, QFileInfo(st).size()}, {u"name"_s, QString()},
                                                                {u"caption"_s, QString()}, {u"sticker"_s, true}, {u"state"_s, u"ready"_s}}});
        auto &me1 = addMessage(t, me, ago(80), u"Ich versuch's, muss aber vorher noch das Rad aus der Werkstatt holen"_s);
        auto &q = addMessage(t, mia, ago(14), u"Die schließen um 18 Uhr, oder? Sonst kann ich dich auch abholen 🚲"_s);
        quote(q, me1);
        addMessage(t, mia, ago(12), u"Und bring eine Jacke mit, es soll kühl werden"_s);
        m_threads[t].insert(u"unread"_s, 2);
    }

    // --- Hiking group: many messages (paging), photos, quotes, reactions, unread
    const QString hike = u"g:"_s + hexId(1);
    {
        addThread(hike, u"group"_s, u"Wandergruppe Harz"_s,
                  av(u"hike"_s, MockImages::Avatar::Mountains, QColor(0x8f, 0xc3, 0xe8), QColor(0xf2, 0xc1, 0x8d), 31));
        m_groups.insert(hike, Group{u"Monatliche Touren im Harz. Treffpunkt meistens Bahnhof Bad Harzburg."_s,
                                    u"https://signal.group/#CjQKIExample-mock-invite-link"_s,
                                    {{me, u"admin"_s}, {lena, u"admin"_s}, {ben, u"member"_s}, {jonas, u"member"_s}, {clara, u"member"_s}},
                                    {paul}});
        addSystem(hike, at(40, 19, 0), u"group_update"_s, lena);
        const QStringList filler = {u"Wer ist beim nächsten Mal dabei?"_s, u"Ich!"_s, u"Bin dabei 👍"_s,
                                    u"Treffpunkt wie immer?"_s, u"Ja, 8:30 am Bahnhof"_s, u"Ich bringe Kaffee mit"_s,
                                    u"Wetter sieht gut aus"_s, u"Hat jemand Stöcke übrig?"_s, u"Ich hab zwei Paar"_s,
                                    u"Super, danke!"_s};
        const QStringList who = {lena, ben, jonas, clara, me};
        for (int i = 0; i < 60; ++i)
            addMessage(hike, who.at((i * 7) % who.size()), at(30 - i / 3, 9 + (i % 3) * 4, (i * 13) % 60), filler.at(i % filler.size()));
        addMessage(hike, lena, at(3, 19, 30), u"Samstag geht's auf den Brocken! Wer kommt mit?"_s);
        auto &ich = addMessage(hike, me, at(3, 19, 42), u"Ich bin dabei"_s);
        react(ich, u"🎉"_s, {lena});
        addMessage(hike, ben, at(3, 20, 1), u"Ich auch, sofern ich den frühen Zug schaffe 😅"_s);
        auto &plan = addMessage(hike, lena, ago(180), u"Treffpunkt 8:30 am Bahnhof Bad Harzburg. Strecke ca. 18 km, 900 hm."_s);
        react(plan, u"👍"_s, {ben, jonas, me});
        auto &lake = addMessage(hike, clara, ago(150), u"Letztes Jahr am Oderteich, zur Einstimmung"_s);
        lake.insert(u"attachments"_s, QJsonArray{photo(u"lake"_s, MockImages::Photo::Lake, 1600, 1067, 17)});
        react(lake, u"😍"_s, {lena, me});
        react(lake, u"🏔️"_s, {ben});
        auto &rq = addMessage(hike, jonas, ago(70), u"Muss ich Grödel mitnehmen oder ist oben schon alles frei?"_s);
        auto &ans = addMessage(hike, lena, ago(64), u"Oben liegt noch Schnee, lieber mitnehmen"_s);
        quote(ans, rq);
        addMessage(hike, ben, ago(40), u"Ich hab noch ein Paar übrig, falls jemand braucht"_s);
        auto &bv = addMessage(hike, ben, ago(39), QString());
        bv.insert(u"attachments"_s, QJsonArray{QJsonObject{{u"index"_s, 0}, {u"mime"_s, u"audio/aac"_s}, {u"file"_s, QString()},
                                                           {u"thumb"_s, QString()}, {u"width"_s, 0}, {u"height"_s, 0},
                                                           {u"size"_s, 41250}, {u"name"_s, QString()}, {u"caption"_s, QString()},
                                                           {u"sticker"_s, false}, {u"voice_note"_s, true}, {u"state"_s, u"remote"_s}}});
        auto &forest = addMessage(hike, clara, ago(33), u"Vom letzten Mal im Ilsetal"_s);
        forest.insert(u"attachments"_s, QJsonArray{photo(u"forest"_s, MockImages::Photo::Forest, 900, 1200, 23)});
        addMessage(hike, jonas, ago(31), u"Wie schön! 🌲"_s);
        m_threads[hike].insert(u"unread"_s, 5);
    }

    // --- Jonas: yesterday, deleted message, file, outgoing statuses
    {
        const QString t = u"c:"_s + jonas;
        addThread(t, u"contact"_s, m_contacts[jonas].name(), m_contacts[jonas].avatar);
        addMessage(t, jonas, at(1, 16, 20), u"Kannst du dir den Vertrag für die WG nochmal anschauen?"_s);
        auto &file = addMessage(t, jonas, at(1, 16, 21), QString());
        file.insert(u"attachments"_s, QJsonArray{QJsonObject{{u"index"_s, 0}, {u"mime"_s, u"application/pdf"_s}, {u"file"_s, QString()},
                                                             {u"thumb"_s, QString()}, {u"width"_s, 0}, {u"height"_s, 0},
                                                             {u"size"_s, 482133}, {u"name"_s, u"Mietvertrag-Entwurf.pdf"_s},
                                                             {u"state"_s, u"remote"_s}}});
        auto &del = addMessage(t, jonas, at(1, 16, 23), QString());
        del.insert(u"deleted"_s, true);
        addMessage(t, me, at(1, 21, 4), u"Mach ich heute Abend"_s);
        auto &d = addMessage(t, me, at(1, 21, 5), u"Paragraph 4 mit der Kaution würde ich nochmal nachfragen"_s);
        d.insert(u"status"_s, u"delivered"_s);
    }

    // --- Family group: muted, photos
    {
        const QString fam = u"g:"_s + hexId(2);
        addThread(fam, u"group"_s, u"Familie"_s, av(u"family"_s, MockImages::Avatar::Sun, QColor(0xff, 0xc8, 0x6b), QColor(0xe0, 0x6b, 0x4d), 9));
        m_groups.insert(fam, Group{QString(), QString(), {{me, u"member"_s}, {mama, u"admin"_s}, {papa, u"member"_s}, {hanna, u"member"_s}}, {}});
        m_threads[fam].insert(u"muted_until"_s, -1);
        addMessage(fam, mama, at(2, 10, 0), u"Wer kommt am Sonntag zum Kaffee?"_s);
        auto &h = addMessage(fam, hanna, at(2, 10, 12), u"Ich bringe Kuchen mit 🍰"_s);
        react(h, u"❤️"_s, {mama, papa});
        addMessage(fam, papa, at(2, 11, 30), u"Bilder vom Ausflug"_s);
        auto &s = addMessage(fam, papa, at(2, 11, 31), QString());
        s.insert(u"attachments"_s, QJsonArray{photo(u"sunset"_s, MockImages::Photo::Sunset, 1400, 933, 3)});
        addMessage(fam, me, at(2, 12, 2), u"Wunderschön!"_s);
    }

    // --- Note to self
    {
        const QString t = u"n:self"_s;
        addThread(t, u"self"_s, u"Note to Self"_s, m_avatar);
        addMessage(t, me, at(3, 8, 15), u"Einkaufen: Hafermilch, Tomaten, Feta, Brot"_s);
        addMessage(t, me, at(3, 8, 16), u"WLAN Gäste: siehe Zettel am Kühlschrank"_s);
    }

    // --- Lena: missed call system message
    {
        const QString t = u"c:"_s + lena;
        addThread(t, u"contact"_s, m_contacts[lena].name(), m_contacts[lena].avatar);
        addMessage(t, lena, at(5, 17, 0), u"Danke fürs Ausleihen vom Zelt!"_s);
        addMessage(t, me, at(5, 17, 10), u"Gerne, war ja trocken 😄"_s);
        auto &call = addMessage(t, lena, at(4, 19, 45), u"Verpasster Sprachanruf"_s);
        call.insert(u"kind"_s, u"call"_s);
        // Lena turned on disappearing messages (one week); later messages carry the timer.
        addSystem(t, at(4, 20, 0), u"expire_timer:604800"_s, lena);
        addMessage(t, lena, at(4, 20, 1), u"Hab mal verschwindende Nachrichten angemacht"_s).insert(u"expires_in"_s, 604800);
        addMessage(t, me, at(4, 20, 3), u"Gute Idee 👍"_s).insert(u"expires_in"_s, 604800);
    }

    // --- Finn: found by username, draft
    {
        const QString t = u"c:"_s + finn;
        addThread(t, u"contact"_s, m_contacts[finn].name());
        addMessage(t, finn, at(6, 14, 2), u"Hi, hier ist Finn vom Repair-Café"_s);
        addMessage(t, me, at(6, 14, 30), u"Hallo Finn! Danke für die Hilfe mit dem Toaster"_s);
        m_threads[t].insert(u"draft"_s, u"Kannst du mir die Adresse vom"_s);
    }

    // --- Balcony solar group: I'm admin, failed message, description
    {
        const QString g = u"g:"_s + hexId(3);
        addThread(g, u"group"_s, u"Balkonkraftwerk Sammelbestellung"_s);
        m_groups.insert(g, Group{u"Sammelbestellung für die Nachbarschaft. Lieferung voraussichtlich Ende des Monats."_s,
                                 u"https://signal.group/#CjQKIExample-mock-invite-solar"_s,
                                 {{me, u"admin"_s}, {david, u"member"_s}, {emma, u"member"_s}, {paul, u"member"_s}, {ghost, u"member"_s}}, {}});
        addSystem(g, at(9, 20, 0), u"group_update"_s, me);
        addMessage(g, me, at(9, 20, 2), u"Hier sammeln wir die Bestellungen. Bitte bis Freitag melden!"_s);
        addMessage(g, emma, at(8, 8, 30), u"Ich nehme ein Set mit 2 Modulen"_s);
        addMessage(g, david, at(7, 19, 5), u"Für mich eins mit Speicher, falls das geht"_s);
        addMessage(g, ghost, at(7, 20, 12), u"Ich wäre auch dabei, 1 Set bitte"_s);
        addMessage(g, paul, at(7, 21, 0), u"Ich auch!"_s);
        auto &f = addMessage(g, me, at(6, 22, 40), u"Liste ist aktualisiert, Zahlung bitte bis Montag"_s);
        f.insert(u"status"_s, u"failed"_s);
    }

    // --- Kai: number only, no profile name (the phone book can name him)
    {
        const QString t = u"c:"_s + kai;
        addThread(t, u"contact"_s, nameOf(kai));
        addMessage(t, kai, at(10, 18, 30), u"Hi, hier ist Kai, wir haben uns beim Flohmarkt kennengelernt"_s);
        addMessage(t, me, at(10, 18, 45), u"Hallo Kai! Klar, der mit dem Plattenspieler 😄"_s);
    }

    // --- Emma, older
    {
        const QString t = u"c:"_s + emma;
        addThread(t, u"contact"_s, m_contacts[emma].name(), m_contacts[emma].avatar);
        addMessage(t, emma, at(14, 11, 0), u"Hast du noch die Nummer vom Elektriker?"_s);
        addMessage(t, me, at(14, 11, 20), u"Schick ich dir gleich"_s);
    }

    // --- Archived
    {
        const QString t = u"c:"_s + david;
        addThread(t, u"contact"_s, m_contacts[david].name()).insert(u"archived"_s, true);
        addMessage(t, david, at(60, 9, 0), u"Danke nochmal für die Hilfe beim Umzug!"_s);
        const QString g = u"g:"_s + hexId(4);
        addThread(g, u"group"_s, u"Umzug Oktober"_s, av(u"move"_s, MockImages::Avatar::Bokeh, QColor(0x6b, 0x8e, 0xd6), QColor(0x45, 0xb0, 0xa0), 41))
            .insert(u"archived"_s, true);
        m_groups.insert(g, Group{QString(), QString(), {{me, u"member"_s}, {david, u"admin"_s}, {ben, u"member"_s}}, {}});
        auto &city = addMessage(g, ben, at(45, 21, 0), u"Geschafft! Blick vom neuen Balkon"_s);
        city.insert(u"attachments"_s, QJsonArray{photo(u"city"_s, MockImages::Photo::City, 1200, 800, 5)});
    }

    m_devices = QJsonArray{
        QJsonObject{{u"id"_s, 1}, {u"name"_s, u"Pixel 7"_s}, {u"created"_s, at(400, 10, 0)}, {u"last_seen"_s, ago(30)}},
        QJsonObject{{u"id"_s, 2}, {u"name"_s, u"Laptop"_s}, {u"created"_s, at(120, 18, 0)}, {u"last_seen"_s, at(2, 22, 0)}},
        QJsonObject{{u"id"_s, 3}, {u"name"_s, u"Sigmo (Moto G60s)"_s}, {u"created"_s, at(10, 12, 0)}, {u"last_seen"_s, nowMs()}},
    };
    finishThreads();
}

void MockCore::finishThreads()
{
    for (auto it = m_threads.begin(); it != m_threads.end(); ++it)
        refreshThread(it.key(), false);
}

// ---------------------------------------------------------------- helpers

QString MockCore::nameOf(const QString &aci) const
{
    if (aci == m_selfAci)
        return QString(m_given + QLatin1Char(' ') + m_family).trimmed();
    const auto c = m_contacts.value(aci);
    if (!c.name().isEmpty())
        return c.name();
    if (!c.number.isEmpty())
        return c.number;
    return c.username.isEmpty() ? aci : c.username;
}

QJsonObject MockCore::contactJson(const Contact &c) const
{
    return QJsonObject{{u"aci"_s, c.aci}, {u"name"_s, c.name()}, {u"number"_s, c.number}, {u"username"_s, c.username},
                       {u"avatar"_s, c.avatar}, {u"blocked"_s, c.blocked}};
}

QJsonObject *MockCore::findMessage(const QString &thread, const QString &author, qint64 ts)
{
    auto &list = m_messages[thread];
    for (auto &m : list) {
        if (m.value(u"ts"_s).toInteger() == ts && (author.isEmpty() || m.value(u"author"_s).toString() == author))
            return &m;
    }
    return nullptr;
}

QJsonObject *MockCore::findMessageById(qint64 id)
{
    for (auto &list : m_messages) {
        for (auto &m : list) {
            if (m.value(u"id"_s).toInteger() == id)
                return &m;
        }
    }
    return nullptr;
}

void MockCore::refreshThread(const QString &thread, bool emitEvent)
{
    if (!m_threads.contains(thread))
        return;
    auto &t = m_threads[thread];
    const auto &list = m_messages.value(thread);
    // Like the core: last_ts from the newest message that is not deleted (system messages count), snippet and
    // author from the newest one that is neither deleted nor a system message.
    t.insert(u"last_ts"_s, 0);
    t.insert(u"last_snippet"_s, QString());
    t.insert(u"last_author"_s, QString());
    t.insert(u"last_author_aci"_s, QString());
    bool haveTs = false;
    for (auto it = list.crbegin(); it != list.crend(); ++it) {
        const auto &m = *it;
        if (m.value(u"deleted"_s).toBool())
            continue;
        if (!haveTs) {
            t.insert(u"last_ts"_s, m.value(u"ts"_s));
            haveTs = true;
        }
        if (m.value(u"kind"_s).toString() == u"system"_s)
            continue;
        QString snippet = m.value(u"body"_s).toString().left(200);
        const auto atts = m.value(u"attachments"_s).toArray();
        if (snippet.isEmpty() && !atts.isEmpty()) {
            const auto a = atts.first().toObject();
            snippet = a.value(u"name"_s).toString();
            if (snippet.isEmpty())
                snippet = a.value(u"mime"_s).toString();
        }
        const QString author = m.value(u"author"_s).toString();
        t.insert(u"last_snippet"_s, snippet);
        t.insert(u"last_author"_s, author == m_selfAci ? QString() : nameOf(author));
        t.insert(u"last_author_aci"_s, author);
        break;
    }
    if (m_groups.contains(thread))
        t.insert(u"member_count"_s, m_groups[thread].members.size());
    if (thread.startsWith(u"c:"_s))
        t.insert(u"blocked"_s, m_contacts.value(thread.mid(2)).blocked);
    // The core always sends the timer (0 = off); sample threads take it from their last timer line.
    if (!t.contains(u"expire_timer"_s))
        t.insert(u"expire_timer"_s, expireTimerOf(thread));
    if (emitEvent)
        emitThread(thread);
}

void MockCore::emitThread(const QString &thread)
{
    emitNow(u"thread_updated"_s, {{u"thread"_s, m_threads.value(thread)}});
}

QJsonArray MockCore::search(const QJsonObject &q) const
{
    // Like the core: trimmed text as a case-insensitive substring of the current text, captions and file names;
    // never deleted or system messages; one thread or all; newest first; limit 50 by default, at most 500.
    const QString text = q.value(u"text"_s).toString().trimmed();
    const QString only = q.value(u"thread"_s).toString();
    const int limit = std::clamp(q.value(u"limit"_s).toInt(50), 1, 500);
    if (text.isEmpty())
        return {};
    QList<QJsonObject> hits;
    for (auto it = m_messages.cbegin(); it != m_messages.cend(); ++it) {
        if (!only.isEmpty() && it.key() != only)
            continue;
        for (const auto &m : it.value()) {
            if (m.value(u"deleted"_s).toBool() || m.value(u"kind"_s).toString() != u"text"_s)
                continue;
            bool found = m.value(u"body"_s).toString().contains(text, Qt::CaseInsensitive);
            for (const auto &a : m.value(u"attachments"_s).toArray()) {
                const auto o = a.toObject();
                found = found || o.value(u"caption"_s).toString().contains(text, Qt::CaseInsensitive)
                    || o.value(u"name"_s).toString().contains(text, Qt::CaseInsensitive);
            }
            if (found)
                hits << m;
        }
    }
    std::sort(hits.begin(), hits.end(), [](const QJsonObject &a, const QJsonObject &b) {
        return a.value(u"ts"_s).toInteger() > b.value(u"ts"_s).toInteger();
    });
    QJsonArray out;
    for (const auto &m : hits) {
        if (out.size() >= limit)
            break;
        out.append(m);
    }
    return out;
}

int MockCore::expireTimerOf(const QString &thread) const
{
    const auto t = m_threads.value(thread);
    if (t.contains(u"expire_timer"_s))
        return t.value(u"expire_timer"_s).toInt();
    const auto &list = m_messages.value(thread);
    for (auto it = list.crbegin(); it != list.crend(); ++it) {
        const QString body = it->value(u"body"_s).toString();
        if (it->value(u"kind"_s).toString() == u"system"_s && body.startsWith(u"expire_timer:"_s))
            return body.mid(13).toInt();
    }
    return 0;
}

int MockCore::unreadTotal() const
{
    // Like the core: muted threads do not count, archived ones do.
    int total = 0;
    for (const auto &t : std::as_const(m_threads)) {
        const qint64 muted = t.value(u"muted_until"_s).toInteger();
        if (muted < 0 || muted > nowMs())
            continue;
        total += t.value(u"unread"_s).toInt();
    }
    return total;
}

void MockCore::emitUnreadTotal()
{
    emitNow(u"unread_total"_s, {{u"count"_s, unreadTotal()}});
}

void MockCore::emitNow(const QString &type, QJsonObject payload)
{
    payload.insert(u"ev"_s, type);
    deliver(payload);
}

void MockCore::emitLater(int ms, const QString &type, const QJsonObject &payload)
{
    QTimer::singleShot(ms, this, [this, type, payload] { emitNow(type, payload); });
}

void MockCore::finish(qint64 id, bool ok, const QString &error, const QJsonObject &data)
{
    QJsonObject r{{u"id"_s, id}, {u"ok"_s, ok}, {u"data"_s, data}};
    if (!error.isEmpty())
        r.insert(u"error"_s, error);
    emitLater(150, u"result"_s, r);
}

void MockCore::setStatusLater(const QString &thread, qint64 id, const QString &status, int ms)
{
    QTimer::singleShot(ms, this, [this, thread, id, status] {
        if (auto *m = findMessageById(id)) {
            if (m->value(u"status"_s).toString() == u"failed"_s)
                return;
            m->insert(u"status"_s, status);
            emitNow(u"message_updated"_s, {{u"message"_s, *m}});
        }
        Q_UNUSED(thread)
    });
}

QJsonObject MockCore::account() const
{
    return QJsonObject{{u"state"_s, m_accountState}, {u"number"_s, m_accountState == u"registered"_s ? m_selfNumber : QString()},
                       {u"aci"_s, m_accountState == u"registered"_s ? m_selfAci : QString()},
                       {u"device_id"_s, m_primary ? 1 : 3}, {u"primary"_s, m_primary}};
}

QJsonObject MockCore::profileJson() const
{
    return QJsonObject{{u"given_name"_s, m_given}, {u"family_name"_s, m_family}, {u"about"_s, m_about},
                       {u"avatar"_s, m_avatar}, {u"number"_s, m_selfNumber}, {u"username"_s, m_username}};
}

QJsonObject MockCore::groupJson(const QString &group) const
{
    const auto g = m_groups.value(group);
    const auto t = m_threads.value(group);
    QJsonArray members, pending;
    bool admin = false;
    for (const auto &[aci, role] : g.members) {
        members.append(QJsonObject{{u"aci"_s, aci}, {u"name"_s, nameOf(aci)}, {u"role"_s, role}});
        if (aci == m_selfAci && role == u"admin"_s)
            admin = true;
    }
    for (const auto &aci : g.pending)
        pending.append(QJsonObject{{u"aci"_s, aci}, {u"name"_s, nameOf(aci)}});
    return QJsonObject{{u"thread"_s, group}, {u"title"_s, t.value(u"title"_s)}, {u"description"_s, g.description},
                       {u"avatar"_s, t.value(u"avatar"_s)}, {u"members"_s, members}, {u"pending"_s, pending},
                       {u"invite_link"_s, g.inviteLink}, {u"i_am_admin"_s, admin}};
}

void MockCore::groupSystem(const QString &group, const QString &code)
{
    auto &m = addSystem(group, nowMs(), code, m_selfAci);
    emitNow(u"message_new"_s, {{u"message"_s, m}});
    refreshThread(group);
    emitNow(u"group_updated"_s, {{u"thread"_s, group}});
}

void MockCore::receive(const QString &thread, const QString &author, const QString &body)
{
    if (!m_threads.contains(thread))
        return;
    auto &m = addMessage(thread, author, nowMs(), body);
    const QJsonObject msg = m;
    emitNow(u"typing"_s, {{u"thread"_s, thread}, {u"author"_s, author}, {u"started"_s, false}});
    emitNow(u"message_new"_s, {{u"message"_s, msg}});
    auto &t = m_threads[thread];
    t.insert(u"unread"_s, t.value(u"unread"_s).toInt() + 1);
    refreshThread(thread);
    emitUnreadTotal();
    const qint64 muted = t.value(u"muted_until"_s).toInteger();
    if (muted == 0 || (muted > 0 && muted < nowMs()))
        emitNow(u"notify"_s, {{u"thread"_s, thread}, {u"message_id"_s, msg.value(u"id"_s)}, {u"title"_s, t.value(u"title"_s)},
                              {u"body"_s, body}, {u"sender_name"_s, nameOf(author)}, {u"avatar"_s, t.value(u"avatar"_s)}});
}

void MockCore::simulateTyping(const QString &thread)
{
    QString author;
    if (thread.startsWith(u"c:"_s))
        author = thread.mid(2);
    else if (m_groups.contains(thread)) {
        for (const auto &[aci, role] : m_groups[thread].members)
            if (aci != m_selfAci) {
                author = aci;
                break;
            }
    }
    if (!author.isEmpty())
        emitNow(u"typing"_s, {{u"thread"_s, thread}, {u"author"_s, author}, {u"started"_s, true}});
}

void MockCore::simulateSendCaptcha()
{
    m_captchaToken = QUuid::createUuid().toString(QUuid::WithoutBraces);
    emitNow(u"captcha_required"_s, {{u"scope"_s, u"send"_s}, {u"token"_s, m_captchaToken},
                                    {u"options"_s, QJsonArray{u"recaptcha"_s, u"pushChallenge"_s}}});
}

void MockCore::simulateIncomingCall(const QString &thread, bool video)
{
    emitNow(u"call_incoming"_s, {{u"thread"_s, thread}, {u"video"_s, video}});
}

void MockCore::simulateStep()
{
    if (m_accountState != u"registered"_s)
        return;
    struct Line {
        const char *key;
        bool group;
        const char *text;
    };
    static const Line lines[] = {
        {"mia", false, "Bin gleich da 🙂"},
        {"lena", true, "Ich hab noch Platz im Auto für zwei Leute"},
        {"jonas", false, "Danke dir, hab's weitergeleitet"},
        {"ben", true, "Wer bringt die Karte mit?"},
        {"mia", false, "Hast du die Fotos noch?"},
        {"clara", true, "Ich backe Müsliriegel für alle"},
    };
    const auto &line = lines[m_simStep % (sizeof(lines) / sizeof(lines[0]))];
    ++m_simStep;
    const QString author = m_keys.value(QString::fromLatin1(line.key));
    QString thread = u"c:"_s + author;
    if (line.group) {
        for (auto it = m_groups.cbegin(); it != m_groups.cend(); ++it)
            if (m_threads.value(it.key()).value(u"title"_s).toString() == u"Wandergruppe Harz"_s)
                thread = it.key();
    }
    emitNow(u"typing"_s, {{u"thread"_s, thread}, {u"author"_s, author}, {u"started"_s, true}});
    const QString text = QString::fromUtf8(line.text);
    QTimer::singleShot(3500, this, [this, thread, author, text] { receive(thread, author, text); });
}

// ---------------------------------------------------------------- commands

qint64 MockCore::sendCommand(const QJsonObject &c)
{
    const qint64 id = m_nextCommand++;
    const QString cmd = c.value(u"cmd"_s).toString();
    const QString thread = c.value(u"thread"_s).toString();

    if (cmd == u"demo"_s) {
        // Scripted events of the demo mode.
        const QString action = c.value(u"action"_s).toString();
        if (action == u"typing"_s)
            simulateTyping(thread);
        else if (action == u"call"_s)
            simulateIncomingCall(thread, c.value(u"video"_s).toBool());
        else if (action == u"send_captcha"_s)
            simulateSendCaptcha();
        else if (action == u"receive"_s)
            simulateStep();
        else {
            finish(id, false, u"unknown_action"_s);
            return id;
        }
        finish(id, true);
    } else if (cmd == u"cancel_linking"_s) {
        const bool linking = m_accountState == u"linking"_s;
        if (linking) {
            m_accountState = u"unregistered"_s;
            emitLater(50, u"account_state"_s, account());
        }
        finish(id, true, {}, {{u"cancelled"_s, linking}});
    } else if (cmd == u"link_secondary"_s) {
        m_primary = false;
        m_accountState = u"linking"_s;
        emitLater(50, u"account_state"_s, account());
        const QString url = u"sgnl://linkdevice?uuid=%1&pub_key=BXq3mO9yJ2kT0vZr8cLwP4sNfHaGd5eUiQ7xR1bVtYz6"_s.arg(
            QUuid::createUuid().toString(QUuid::WithoutBraces).left(22));
        emitLater(700, u"provisioning_url"_s, {{u"url"_s, url}});
        QTimer::singleShot(m_linkDelayMs, this, [this] {
            if (m_accountState != u"linking"_s)
                return;
            m_accountState = u"registered"_s;
            emitNow(u"account_state"_s, account());
            emitNow(u"connection"_s, {{u"state"_s, u"online"_s}});
            emitUnreadTotal();
        });
        finish(id, true);
    } else if (cmd == u"register_primary"_s) {
        m_primary = true;
        m_accountState = u"registering"_s;
        m_pendingPhone = c.value(u"phone"_s).toString();
        emitLater(50, u"account_state"_s, account());
        if (c.value(u"captcha"_s).toString().isEmpty() && c.value(u"transport"_s).toString() != u"voice"_s) {
            emitLater(600, u"registration"_s, {{u"step"_s, u"captcha_required"_s}});
        } else {
            emitLater(800, u"registration"_s, {{u"step"_s, u"code_sent"_s}});
            emitLater(1000, u"registration"_s, {{u"step"_s, u"voice_available"_s}, {u"in_seconds"_s, 60}});
        }
        finish(id, true);
    } else if (cmd == u"confirm_code"_s) {
        const QString code = c.value(u"code"_s).toString();
        if (code.size() < 6) {
            emitLater(400, u"registration"_s, {{u"step"_s, u"failed"_s}, {u"message"_s, u"wrong code"_s}});
            finish(id, false, u"wrong_code"_s);
        } else if (code.startsWith(u'9')) {
            // Registration lock, as the core reports it (restoring with the PIN is not implemented).
            emitLater(400, u"registration"_s, {{u"step"_s, u"failed"_s}, {u"message"_s, u"registration_lock"_s}});
            finish(id, false, u"registration_lock"_s);
        } else {
            if (!m_pendingPhone.isEmpty())
                m_selfNumber = m_pendingPhone;
            QTimer::singleShot(900, this, [this] {
                m_accountState = u"registered"_s;
                emitNow(u"account_state"_s, account());
                emitNow(u"connection"_s, {{u"state"_s, u"online"_s}});
                emitUnreadTotal();
            });
            finish(id, true);
        }
    } else if (cmd == u"set_pin"_s) {
        finish(id, true);
    } else if (cmd == u"logout"_s) {
        m_accountState = u"unregistered"_s;
        emitLater(200, u"account_state"_s, account());
        finish(id, true);
    } else if (cmd == u"devices"_s) {
        finish(id, true, {}, {{u"devices"_s, m_devices}});
    } else if (cmd == u"unlink_device"_s) {
        const int dev = c.value(u"device_id"_s).toInt();
        for (int i = 0; i < m_devices.size(); ++i)
            if (m_devices.at(i).toObject().value(u"id"_s).toInt() == dev) {
                m_devices.removeAt(i);
                break;
            }
        finish(id, true, {}, {{u"devices"_s, m_devices}});
    } else if (cmd == u"connect"_s) {
        emitLater(100, u"connection"_s, {{u"state"_s, u"connecting"_s}});
        emitLater(600, u"connection"_s, {{u"state"_s, u"online"_s}});
        if (c.value(u"mode"_s).toString() == u"drain"_s)
            emitLater(900, u"queue_empty"_s, {});
        finish(id, true);
    } else if (cmd == u"disconnect"_s) {
        emitLater(100, u"connection"_s, {{u"state"_s, u"offline"_s}});
        finish(id, true);
    } else if (cmd == u"send"_s) {
        if (!m_threads.contains(thread)) {
            finish(id, false, u"unknown_thread"_s);
            return id;
        }
        auto &m = addMessage(thread, m_selfAci, nowMs(), c.value(u"body"_s).toString());
        m.insert(u"status"_s, u"pending"_s);
        m.insert(u"expires_in"_s, expireTimerOf(thread));
        const auto q = c.value(u"quote"_s).toObject();
        if (!q.isEmpty()) {
            if (auto *target = findMessage(thread, q.value(u"author"_s).toString(), q.value(u"ts"_s).toInteger()))
                quote(m, *target);
        }
        QJsonArray atts;
        int index = 0;
        for (const auto &p : c.value(u"attachments"_s).toArray()) {
            // A path, or {path, voice_note} for a voice message.
            const QString path = p.isObject() ? p.toObject().value(u"path"_s).toString() : p.toString();
            const bool voiceNote = p.toObject().value(u"voice_note"_s).toBool();
            const QImage img(path);
            const QString mime = voiceNote ? u"audio/aac"_s : img.isNull() ? u"application/octet-stream"_s : u"image/jpeg"_s;
            QJsonObject a{{u"index"_s, index++}, {u"file"_s, path}, {u"thumb"_s, img.isNull() ? QString() : path},
                          {u"width"_s, img.width()}, {u"height"_s, img.height()}, {u"size"_s, QFileInfo(path).size()},
                          {u"name"_s, voiceNote ? QString() : QFileInfo(path).fileName()}, {u"state"_s, u"ready"_s},
                          {u"mime"_s, mime}, {u"voice_note"_s, voiceNote}, {u"sticker"_s, false}, {u"caption"_s, QString()}};
            atts.append(a);
        }
        m.insert(u"attachments"_s, atts);
        const QJsonObject msg = m;
        const qint64 mid = msg.value(u"id"_s).toInteger();
        m_threads[thread].insert(u"draft"_s, QString());
        emitNow(u"message_new"_s, {{u"message"_s, msg}});
        refreshThread(thread);
        setStatusLater(thread, mid, u"sent"_s, 500);
        if (thread != u"n:self"_s) {
            setStatusLater(thread, mid, u"delivered"_s, 1400);
            setStatusLater(thread, mid, u"read"_s, 4000);
        }
        finish(id, true, {}, {{u"message_id"_s, mid}, {u"ts"_s, msg.value(u"ts"_s)}});
    } else if (cmd == u"react"_s) {
        auto *m = findMessage(thread, c.value(u"target_author"_s).toString(), c.value(u"target_ts"_s).toInteger());
        if (!m) {
            finish(id, false, u"not_found"_s);
            return id;
        }
        const QString emoji = c.value(u"emoji"_s).toString();
        const bool remove = c.value(u"remove"_s).toBool();
        const QString myName = nameOf(m_selfAci);
        QJsonArray out;
        // One reaction per person: drop my previous one first.
        for (const auto &v : m->value(u"reactions"_s).toArray()) {
            auto r = v.toObject();
            if (r.value(u"mine"_s).toBool()) {
                QJsonArray authors;
                for (const auto &a : r.value(u"authors"_s).toArray())
                    if (a.toString() != myName)
                        authors.append(a);
                r.insert(u"authors"_s, authors);
                r.insert(u"count"_s, r.value(u"count"_s).toInt() - 1);
                r.insert(u"mine"_s, false);
            }
            if (r.value(u"count"_s).toInt() > 0)
                out.append(r);
        }
        if (!remove) {
            bool merged = false;
            for (int i = 0; i < out.size(); ++i) {
                auto r = out.at(i).toObject();
                if (r.value(u"emoji"_s).toString() == emoji) {
                    auto authors = r.value(u"authors"_s).toArray();
                    authors.append(myName);
                    r.insert(u"authors"_s, authors);
                    r.insert(u"count"_s, r.value(u"count"_s).toInt() + 1);
                    r.insert(u"mine"_s, true);
                    out.replace(i, r);
                    merged = true;
                }
            }
            if (!merged)
                out.append(QJsonObject{{u"emoji"_s, emoji}, {u"count"_s, 1}, {u"mine"_s, true}, {u"authors"_s, QJsonArray{myName}}});
        }
        m->insert(u"reactions"_s, out);
        emitLater(80, u"message_updated"_s, {{u"message"_s, *m}});
        finish(id, true);
    } else if (cmd == u"edit"_s) {
        auto *m = findMessage(thread, m_selfAci, c.value(u"target_ts"_s).toInteger());
        if (!m) {
            finish(id, false, u"not_found"_s);
            return id;
        }
        m->insert(u"body"_s, c.value(u"body"_s).toString());
        m->insert(u"edited"_s, true);
        emitLater(80, u"message_updated"_s, {{u"message"_s, *m}});
        QTimer::singleShot(100, this, [this, thread] { refreshThread(thread); });
        finish(id, true);
    } else if (cmd == u"delete"_s) {
        auto *m = findMessage(thread, c.value(u"target_author"_s).toString(), c.value(u"target_ts"_s).toInteger());
        if (!m) {
            finish(id, false, u"not_found"_s);
            return id;
        }
        if (c.value(u"scope"_s).toString() == u"everyone"_s) {
            m->insert(u"deleted"_s, true);
            m->insert(u"body"_s, QString());
            m->insert(u"attachments"_s, QJsonArray());
            m->insert(u"reactions"_s, QJsonArray());
            m->insert(u"quote"_s, QJsonValue::Null);
            emitLater(80, u"message_updated"_s, {{u"message"_s, *m}});
        } else {
            const qint64 mid = m->value(u"id"_s).toInteger();
            auto &list = m_messages[thread];
            for (int i = 0; i < list.size(); ++i)
                if (list.at(i).value(u"id"_s).toInteger() == mid) {
                    list.removeAt(i);
                    break;
                }
            emitLater(80, u"message_removed"_s, {{u"thread"_s, thread}, {u"id"_s, mid}});
        }
        QTimer::singleShot(100, this, [this, thread] { refreshThread(thread); });
        finish(id, true);
    } else if (cmd == u"mark_read"_s) {
        if (m_threads.contains(thread) && m_threads[thread].value(u"unread"_s).toInt() > 0) {
            m_threads[thread].insert(u"unread"_s, 0);
            emitThread(thread);
            emitUnreadTotal();
            emitNow(u"notify_clear"_s, {{u"thread"_s, thread}});
        }
        finish(id, true);
    } else if (cmd == u"typing"_s) {
        finish(id, true);
    } else if (cmd == u"set_draft"_s) {
        if (m_threads.contains(thread)) {
            m_threads[thread].insert(u"draft"_s, c.value(u"text"_s).toString());
            emitThread(thread);
        }
        finish(id, true);
    } else if (cmd == u"thread_delete"_s) {
        m_threads.remove(thread);
        m_messages.remove(thread);
        emitLater(50, u"thread_removed"_s, {{u"thread"_s, thread}});
        QTimer::singleShot(60, this, [this] { emitUnreadTotal(); });
        finish(id, true);
    } else if (cmd == u"thread_archive"_s) {
        if (m_threads.contains(thread)) {
            m_threads[thread].insert(u"archived"_s, c.value(u"archived"_s).toBool());
            emitThread(thread);
            emitUnreadTotal();
        }
        finish(id, true);
    } else if (cmd == u"thread_mute"_s) {
        if (m_threads.contains(thread)) {
            m_threads[thread].insert(u"muted_until"_s, c.value(u"until"_s).toInteger());
            emitThread(thread);
            emitUnreadTotal();
        }
        finish(id, true);
    } else if (cmd == u"group_create"_s) {
        const QString g = u"g:"_s + hexId(1000 + int(m_nextId));
        addThread(g, u"group"_s, c.value(u"title"_s).toString(), c.value(u"avatar"_s).toString());
        Group group;
        group.members.append({m_selfAci, u"admin"_s});
        for (const auto &v : c.value(u"members"_s).toArray())
            group.members.append({v.toString(), u"member"_s});
        group.inviteLink = u"https://signal.group/#CjQKIExample-mock-"_s + g.mid(2, 12);
        m_groups.insert(g, group);
        addSystem(g, nowMs(), u"group_update"_s, m_selfAci);
        refreshThread(g);
        finish(id, true, {}, {{u"thread"_s, g}});
    } else if (cmd == u"group_update"_s) {
        const QString g = c.value(u"group"_s).toString();
        if (!m_groups.contains(g)) {
            finish(id, false, u"not_found"_s);
            return id;
        }
        if (c.contains(u"title"_s)) {
            m_threads[g].insert(u"title"_s, c.value(u"title"_s).toString());
            groupSystem(g, u"group_update"_s);
        }
        if (c.contains(u"description"_s)) {
            m_groups[g].description = c.value(u"description"_s).toString();
            groupSystem(g, u"group_update"_s);
        }
        if (c.contains(u"avatar"_s)) {
            m_threads[g].insert(u"avatar"_s, c.value(u"avatar"_s).toString());
            groupSystem(g, u"group_update"_s);
        }
        finish(id, true);
    } else if (cmd == u"group_add_members"_s) {
        const QString g = c.value(u"group"_s).toString();
        if (!m_groups.contains(g)) {
            finish(id, false, u"not_found"_s);
            return id;
        }
        QStringList names;
        for (const auto &v : c.value(u"members"_s).toArray()) {
            m_groups[g].members.append({v.toString(), u"member"_s});
            m_groups[g].pending.removeAll(v.toString());
            names << nameOf(v.toString());
        }
        groupSystem(g, u"group_update"_s);
        finish(id, true);
    } else if (cmd == u"group_remove_member"_s) {
        const QString g = c.value(u"group"_s).toString();
        const QString member = c.value(u"member"_s).toString();
        if (!m_groups.contains(g)) {
            finish(id, false, u"not_found"_s);
            return id;
        }
        auto &members = m_groups[g].members;
        for (int i = 0; i < members.size(); ++i)
            if (members.at(i).first == member) {
                members.removeAt(i);
                break;
            }
        m_groups[g].pending.removeAll(member);
        groupSystem(g, u"group_update"_s);
        finish(id, true);
    } else if (cmd == u"group_leave"_s) {
        const QString g = c.value(u"group"_s).toString();
        if (!m_groups.contains(g)) {
            finish(id, false, u"not_found"_s);
            return id;
        }
        auto &members = m_groups[g].members;
        for (int i = 0; i < members.size(); ++i)
            if (members.at(i).first == m_selfAci) {
                members.removeAt(i);
                break;
            }
        m_threads[g].insert(u"left"_s, true);
        groupSystem(g, u"group_update"_s);
        finish(id, true);
    } else if (cmd == u"profile_set"_s) {
        if (c.contains(u"given_name"_s))
            m_given = c.value(u"given_name"_s).toString();
        if (c.contains(u"family_name"_s))
            m_family = c.value(u"family_name"_s).toString();
        if (c.contains(u"about"_s))
            m_about = c.value(u"about"_s).toString();
        if (c.contains(u"avatar"_s))
            m_avatar = c.value(u"avatar"_s).toString();
        m_threads[u"n:self"_s].insert(u"avatar"_s, m_avatar);
        emitLater(200, u"profile_updated"_s, {{u"profile"_s, profileJson()}});
        finish(id, true);
    } else if (cmd == u"contact_lookup"_s) {
        const QString phone = c.value(u"phone"_s).toString();
        const QString user = c.value(u"username"_s).toString().toLower();
        for (const auto &ct : std::as_const(m_contacts)) {
            if ((!phone.isEmpty() && ct.number == phone) || (!user.isEmpty() && ct.username == user)) {
                finish(id, true, {}, {{u"aci"_s, ct.aci}, {u"name"_s, ct.name()}});
                return id;
            }
        }
        // Anything containing "404" is not on Signal; everything else is found as a new contact.
        if (phone.contains(u"404"_s) || user.contains(u"404"_s) || (phone.isEmpty() && user.isEmpty())) {
            QTimer::singleShot(600, this, [this, id] { finish(id, false, u"not_found"_s); });
            return id;
        }
        const QString aci = addContact(phone.isEmpty() ? user : phone, user.isEmpty() ? QString() : user.section(u'.', 0, 0),
                                       QString(), phone, QString(), user);
        if (!user.isEmpty())
            m_contacts[aci].given[0] = m_contacts[aci].given[0].toUpper();
        const QString t = u"c:"_s + aci;
        addThread(t, u"contact"_s, nameOf(aci));
        QTimer::singleShot(600, this, [this, id, aci, t] {
            emitThread(t);
            finish(id, true, {}, {{u"aci"_s, aci}, {u"name"_s, nameOf(aci)}});
        });
    } else if (cmd == u"attachment_download"_s) {
        auto *m = findMessageById(c.value(u"message_id"_s).toInteger());
        if (!m) {
            finish(id, false, u"not_found"_s);
            return id;
        }
        const int index = c.value(u"index"_s).toInt();
        auto atts = m->value(u"attachments"_s).toArray();
        if (index < atts.size()) {
            auto a = atts.at(index).toObject();
            a.insert(u"state"_s, u"loading"_s);
            atts.replace(index, a);
            m->insert(u"attachments"_s, atts);
            emitLater(50, u"message_updated"_s, {{u"message"_s, *m}});
            const qint64 mid = m->value(u"id"_s).toInteger();
            QTimer::singleShot(1500, this, [this, mid, index] {
                auto *msg = findMessageById(mid);
                if (!msg)
                    return;
                auto list = msg->value(u"attachments"_s).toArray();
                auto a = list.at(index).toObject();
                QString name = a.value(u"name"_s).toString();
                if (name.isEmpty())
                    name = u"attachment-%1-%2"_s.arg(mid).arg(index);
                const QString path = m_dir.path() + u"/"_s + name;
                if (a.value(u"mime"_s).toString().startsWith(u"audio/"_s)) {
                    MockImages::voice(path, 5200, int(mid));
                } else {
                    QFile f(path);
                    if (f.open(QIODevice::WriteOnly))
                        f.write(QByteArray(int(a.value(u"size"_s).toInteger() % 4096), 'x'));
                }
                a.insert(u"state"_s, u"ready"_s);
                a.insert(u"file"_s, path);
                list.replace(index, a);
                msg->insert(u"attachments"_s, list);
                emitNow(u"message_updated"_s, {{u"message"_s, *msg}});
            });
        }
        finish(id, true);
    } else if (cmd == u"block"_s) {
        const bool blocked = c.value(u"blocked"_s).toBool();
        if (c.contains(u"aci"_s)) {
            const QString aci = c.value(u"aci"_s).toString();
            if (m_contacts.contains(aci))
                m_contacts[aci].blocked = blocked;
            refreshThread(u"c:"_s + aci);
        } else {
            const QString g = c.value(u"group"_s).toString();
            if (m_threads.contains(g)) {
                m_threads[g].insert(u"blocked"_s, blocked);
                emitThread(g);
            }
        }
        finish(id, true);
    } else if (cmd == u"thread_set_expiry"_s) {
        if (!m_threads.contains(thread)) {
            finish(id, false, u"not_found"_s);
            return id;
        }
        const int seconds = std::max(0, c.value(u"seconds"_s).toInt());
        m_threads[thread].insert(u"expire_timer"_s, seconds);
        auto &m = addSystem(thread, nowMs(), u"expire_timer:%1"_s.arg(seconds), m_selfAci);
        emitNow(u"message_new"_s, {{u"message"_s, m}});
        refreshThread(thread);
        finish(id, true, {}, {{u"thread"_s, thread}, {u"seconds"_s, seconds}});
    } else if (cmd == u"set_options"_s) {
        bool changed = false;
        for (const auto &key : {u"read_receipts"_s, u"typing_indicators"_s, u"link_previews"_s}) {
            if (c.contains(key) && c.value(key) != m_options.value(key)) {
                m_options.insert(key, c.value(key).toBool());
                changed = true;
            }
        }
        if (changed)
            emitLater(50, u"options"_s, m_options);
        finish(id, true, {}, m_options);
    } else if (cmd == u"submit_captcha"_s) {
        // Any non-empty answer is accepted, except one containing "bad".
        const QString captcha = c.value(u"captcha"_s).toString();
        if (m_captchaToken.isEmpty())
            finish(id, false, u"no_challenge"_s);
        else if (captcha.isEmpty() || captcha.contains(u"bad"_s))
            finish(id, false, u"captcha rejected: invalid"_s);
        else {
            m_captchaToken.clear();
            finish(id, true);
        }
    } else if (cmd == u"verify_identity"_s) {
        const QString aci = c.value(u"aci"_s).toString();
        if (m_contacts.contains(aci))
            m_contacts[aci].verified = c.value(u"verified"_s).toBool();
        finish(id, true);
    } else {
        finish(id, false, u"unknown_command"_s);
    }
    return id;
}

// ---------------------------------------------------------------- queries

QJsonValue MockCore::runQuery(const QJsonObject &q)
{
    const QString name = q.value(u"q"_s).toString();
    if (name == u"account"_s)
        return account();
    if (m_accountState != u"registered"_s && name != u"profile"_s) {
        if (name == u"unread_total"_s)
            return 0;
        return name == u"threads"_s || name == u"messages"_s || name == u"contacts"_s ? QJsonValue(QJsonArray()) : QJsonValue(QJsonValue::Null);
    }
    if (name == u"threads"_s) {
        const bool archived = q.value(u"archived"_s).toBool();
        QList<QJsonObject> list;
        for (const auto &t : std::as_const(m_threads))
            if (t.value(u"archived"_s).toBool() == archived)
                list << t;
        std::sort(list.begin(), list.end(), [](const auto &a, const auto &b) {
            return a.value(u"last_ts"_s).toInteger() > b.value(u"last_ts"_s).toInteger();
        });
        QJsonArray out;
        for (const auto &t : list)
            out.append(t);
        return out;
    }
    if (name == u"thread"_s) {
        const QString id = q.value(u"thread"_s).toString();
        return m_threads.contains(id) ? QJsonValue(m_threads.value(id)) : QJsonValue(QJsonValue::Null);
    }
    if (name == u"unread_total"_s)
        return unreadTotal();
    if (name == u"messages"_s) {
        const auto &list = m_messages.value(q.value(u"thread"_s).toString());
        const qint64 before = q.value(u"before_id"_s).toInteger(0);
        const int limit = q.value(u"limit"_s).toInt(50);
        int end = int(list.size());
        if (before > 0) {
            end = 0;
            while (end < list.size() && list.at(end).value(u"id"_s).toInteger() != before)
                ++end;
        }
        QJsonArray out;
        for (int i = std::max(0, end - limit); i < end; ++i)
            out.append(list.at(i));
        return out;
    }
    if (name == u"search"_s)
        return search(q);
    if (name == u"message"_s) {
        if (auto *m = findMessageById(q.value(u"id"_s).toInteger()))
            return *m;
        return QJsonValue::Null;
    }
    if (name == u"contacts"_s) {
        const QString filter = q.value(u"filter"_s).toString();
        QJsonArray out;
        for (const auto &c : std::as_const(m_contacts)) {
            if (!filter.isEmpty() && !c.name().contains(filter, Qt::CaseInsensitive) && !c.number.contains(filter)
                && !c.username.contains(filter, Qt::CaseInsensitive))
                continue;
            out.append(contactJson(c));
        }
        return out;
    }
    if (name == u"profile"_s)
        return profileJson();
    if (name == u"options"_s)
        return m_options;
    if (name == u"group"_s) {
        const QString g = q.value(u"group"_s).toString();
        return m_groups.contains(g) ? QJsonValue(groupJson(g)) : QJsonValue(QJsonValue::Null);
    }
    if (name == u"identity"_s) {
        const QString aci = q.value(u"aci"_s).toString();
        // 60 digits in 12 groups of five, derived from the ids so it stays stable.
        QString digits;
        QRandomGenerator rng(quint32(qHash(aci) ^ qHash(m_selfAci)));
        for (int i = 0; i < 12; ++i)
            digits += u"%1 "_s.arg(rng.bounded(100000), 5, 10, QLatin1Char('0'));
        return QJsonObject{{u"safety_number"_s, digits.trimmed()}, {u"verified"_s, m_contacts.value(aci).verified}};
    }
    // The bridge turns the core's {"error": ...} answers into null.
    return QJsonValue::Null;
}

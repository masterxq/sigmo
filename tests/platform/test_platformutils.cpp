// SPDX-License-Identifier: AGPL-3.0-or-later
#include "Fakes.h"
#include "platform/AddressBook.h"
#include "platform/NetworkMonitor.h"
#include "platform/ContactDirectory.h"
#include "platform/MessageText.h"
#include "platform/Notifier.h"
#include "platform/PhoneNumbers.h"
#include "platform/PowerState.h"
#include "platform/Settings.h"

#include <KConfigGroup>
#include <KSharedConfig>
#include <QSignalSpy>
#include <QStandardItemModel>
#include <QIcon>
#include <QImage>
#include <QTemporaryDir>
#include <QTest>

using namespace Qt::StringLiterals;

class TestPlatformUtils : public QObject
{
    Q_OBJECT

private Q_SLOTS:
    // ---- PhoneNumbers ----

    void callingCode_data()
    {
        QTest::addColumn<QString>("number");
        QTest::addColumn<QString>("code");
        QTest::newRow("de") << u"+4915112345678"_s << u"+49"_s;
        QTest::newRow("us") << u"+12025550123"_s << u"+1"_s;
        QTest::newRow("ru") << u"+74951234567"_s << u"+7"_s;
        QTest::newRow("at") << u"+436641234567"_s << u"+43"_s;
        QTest::newRow("ie") << u"+353861234567"_s << u"+353"_s;
        QTest::newRow("ch") << u"+41791234567"_s << u"+41"_s;
        QTest::newRow("national") << u"015112345678"_s << QString();
        QTest::newRow("empty") << QString() << QString();
    }
    void callingCode()
    {
        QFETCH(QString, number);
        QFETCH(QString, code);
        QCOMPARE(PhoneNumbers::callingCode(number), code);
    }

    void toE164_data()
    {
        QTest::addColumn<QString>("raw");
        QTest::addColumn<QString>("cc");
        QTest::addColumn<QString>("e164");
        QTest::newRow("intl spaced") << u"+49 151 1234-5678"_s << QString() << u"+4915112345678"_s;
        QTest::newRow("00 prefix") << u"0049 (151) 12345678"_s << QString() << u"+4915112345678"_s;
        QTest::newRow("national") << u"0151 12345678"_s << u"+49"_s << u"+4915112345678"_s;
        QTest::newRow("national no cc") << u"0151 12345678"_s << QString() << QString();
        QTest::newRow("extension") << u"+49 30 1234567 ext 12"_s << QString() << u"+49301234567"_s;
        QTest::newRow("fullwidth digits") << u"+４９１５１１２３４５６７８"_s << QString() << u"+4915112345678"_s;
        QTest::newRow("too short") << u"+49 112"_s << QString() << QString();
        QTest::newRow("too long") << u"+49 1234567890123456"_s << QString() << QString();
        QTest::newRow("letters") << u"call me"_s << u"+49"_s << QString();
        QTest::newRow("us local") << u"(202) 555-0123"_s << u"+1"_s << u"+12025550123"_s;
    }
    void toE164()
    {
        QFETCH(QString, raw);
        QFETCH(QString, cc);
        QFETCH(QString, e164);
        QCOMPARE(PhoneNumbers::toE164(raw, cc), e164);
    }

    // ---- PowerState ----

    void classify_data()
    {
        QTest::addColumn<bool>("hasBattery");
        QTest::addColumn<bool>("onBattery");
        QTest::addColumn<double>("percent");
        QTest::addColumn<uint>("warning");
        QTest::addColumn<Sync::Power>("level");
        QTest::newRow("desktop") << false << false << 0.0 << 1u << Sync::Power::External;
        QTest::newRow("charging") << true << false << 10.0 << 1u << Sync::Power::External;
        QTest::newRow("battery") << true << true << 80.0 << 1u << Sync::Power::Battery;
        QTest::newRow("low by percent") << true << true << 19.0 << 1u << Sync::Power::Low;
        QTest::newRow("low by upower") << true << true << 40.0 << 3u << Sync::Power::Low;
        QTest::newRow("critical by percent") << true << true << 4.0 << 1u << Sync::Power::Critical;
        QTest::newRow("critical by upower") << true << true << 40.0 << 4u << Sync::Power::Critical;
        QTest::newRow("action") << true << true << 40.0 << 5u << Sync::Power::Critical;
    }
    void classify()
    {
        QFETCH(bool, hasBattery);
        QFETCH(bool, onBattery);
        QFETCH(double, percent);
        QFETCH(uint, warning);
        QFETCH(Sync::Power, level);
        QCOMPARE(PowerState::classify(hasBattery, onBattery, percent, warning), level);
    }

    // ---- Notifier content ----

    void composeFull()
    {
        const QList<Notifier::Entry> one{{u"Alice"_s, u"Hi"_s}};
        auto c = Notifier::compose(u"Alice"_s, false, one, 1, Settings::Preview::Full);
        QCOMPARE(c.title, u"Alice"_s);
        QCOMPARE(c.text, u"Hi"_s);
        QVERIFY(c.allowReply);
        QVERIFY(c.showAvatar);

        const QList<Notifier::Entry> group{{u"Alice"_s, u"Hi"_s}, {u"Bob"_s, u"Yo"_s}};
        c = Notifier::compose(u"Friends"_s, true, group, 2, Settings::Preview::Full);
        QCOMPARE(c.title, u"Friends (2)"_s);
        QCOMPARE(c.text, u"Alice: Hi\nBob: Yo"_s);
    }

    void bodyAndNameText()
    {
        QCOMPARE(MessageText::snippet(u"image/jpeg"_s), u"📷 Photo"_s);
        QCOMPARE(MessageText::snippet(u"audio/aac"_s), u"🎤 Voice message"_s);
        QCOMPARE(MessageText::snippet(u"application/pdf"_s), u"📎 File"_s);
        QCOMPARE(MessageText::snippet(u"Hi there"_s), u"Hi there"_s);
        QCOMPARE(MessageText::snippet(u"and/or"_s), u"and/or"_s);
        // Names: a bare ACI is no name.
        ContactDirectory contacts(nullptr);
        QCOMPARE(contacts.displayName(u"7a10c001-5e1f-4a2b-9c3d-a1b2c3d41eef"_s, u"7a10c001-5e1f-4a2b-9c3d-a1b2c3d41eef"_s), u"Unknown"_s);
        QCOMPARE(contacts.displayName(u"x"_s, u"Alice"_s), u"Alice"_s);
        QCOMPARE(contacts.displayName(u"x"_s, u"+4915112345678"_s), u"+49 151 12345678"_s);
        QCOMPARE(contacts.threadTitle(u"n:self"_s, QString()), u"Note to Self"_s);
    }

    void composeKeepsLastLines()
    {
        QList<Notifier::Entry> entries;
        for (int i = 0; i < 8; ++i) {
            entries.append({u"A"_s, QString::number(i)});
        }
        const auto c = Notifier::compose(u"A"_s, false, entries, 8, Settings::Preview::Full);
        QCOMPARE(c.text, u"3\n4\n5\n6\n7"_s);
        QCOMPARE(c.title, u"A (8)"_s);
    }

    void composePrivacy()
    {
        const QList<Notifier::Entry> e{{u"Alice"_s, u"secret"_s}, {u"Alice"_s, u"more"_s}};
        auto c = Notifier::compose(u"Alice"_s, false, e, 2, Settings::Preview::NameOnly);
        QCOMPARE(c.title, u"Alice"_s);
        QCOMPARE(c.text, u"2 new messages"_s);
        QVERIFY(!c.text.contains(u"secret"_s));

        c = Notifier::compose(u"Alice"_s, false, e.mid(0, 1), 1, Settings::Preview::Hidden);
        QCOMPARE(c.title, u"Sigmo"_s);
        QCOMPARE(c.text, u"New message"_s);
        QVERIFY(!c.allowReply);
        QVERIFY(!c.showAvatar);
    }

    // ---- Settings ----

    void settingsDefaultsAndPersistence()
    {
        QTemporaryDir dir;
        const QString path = dir.filePath(u"sigmorc"_s);
        {
            Settings s(KSharedConfig::openConfig(path, KConfig::SimpleConfig));
            QCOMPARE(s.syncMode(), Sync::Mode::Persistent);
            QCOMPARE(s.wakeInterval(), 15);
            QVERIFY(s.nightStretch());
            QCOMPARE(s.nightStartHour(), 23);
            QCOMPARE(s.nightEndHour(), 7);
            QVERIFY(s.lowBatteryStretch());
            QVERIFY(!s.addressBookEnabled());
            QCOMPARE(s.notificationPreview(), Settings::Preview::NameOnly);
            QVERIFY(!s.inlineReply());
            QVERIFY(s.autoCollapseWindow());
            QVERIFY(s.runInBackground());

            QSignalSpy modeSpy(&s, &Settings::syncModeChanged);
            s.setSyncMode(Sync::Mode::Sparse);
            s.setSyncMode(Sync::Mode::Sparse);
            QCOMPARE(modeSpy.size(), 1);
            QSignalSpy intervalSpy(&s, &Settings::wakeIntervalChanged);
            s.setWakeInterval(20); // snaps to the nearest choice
            QCOMPARE(s.wakeInterval(), 15);
            QCOMPARE(intervalSpy.size(), 0);
            s.setWakeInterval(45);
            QCOMPARE(s.wakeInterval(), 30);
            s.setWakeInterval(0);
            QCOMPARE(s.wakeInterval(), 0);
            s.setNotificationPreview(Settings::Preview::Full);
            s.setInlineReply(true);
            s.setAddressBookEnabled(true);
            s.setDefaultCallingCode(u"0049"_s);
            QCOMPARE(s.defaultCallingCode(), u"+49"_s);
            s.setDefaultCallingCode(u"+43"_s);
            s.setDefaultCallingCode(u"+49"_s);
            s.setNightStartHour(25);
        }
        Settings s(KSharedConfig::openConfig(path, KConfig::SimpleConfig));
        QCOMPARE(s.syncMode(), Sync::Mode::Sparse);
        QCOMPARE(s.wakeInterval(), 0);
        QCOMPARE(s.notificationPreview(), Settings::Preview::Full);
        QVERIFY(s.inlineReply());
        QVERIFY(s.addressBookEnabled());
        QCOMPARE(s.defaultCallingCode(), u"+49"_s);
        QCOMPARE(s.nightStartHour(), 23);

        KConfig raw(path, KConfig::SimpleConfig);
        QCOMPARE(raw.group(u"Sync"_s).readEntry("Mode"), u"sparse"_s);
    }

    void settingsAutostartEntry()
    {
        QTemporaryDir dir;
        Settings s(KSharedConfig::openConfig(dir.filePath(u"sigmorc"_s), KConfig::SimpleConfig));
        s.setAutostartDirectory(dir.filePath(u"autostart"_s));
        s.setRunInBackground(false);
        KConfig entry(s.autostartEntryPath(), KConfig::SimpleConfig);
        QVERIFY(entry.group(u"Desktop Entry"_s).readEntry("Hidden", false));
        s.setRunInBackground(true);
        entry.reparseConfiguration();
        QVERIFY(!entry.group(u"Desktop Entry"_s).readEntry("Hidden", false));
        QCOMPARE(entry.group(u"Desktop Entry"_s).readEntry("Exec"), u"sigmo --background"_s);
    }

    // ---- NetworkMonitor without backend ----

    void networkProbeFallback()
    {
        VirtualClock clock;
        bool route = false;
        int probes = 0;
        NetworkMonitor m(
            NetworkMonitor::Source::ProbeOnly,
            [&] {
                ++probes;
                return route;
            },
            &clock);
        QVERIFY(!m.hasBackend());
        QCOMPARE(m.network(), Sync::Network::Offline);
        QCOMPARE(probes, 1);
        QSignalSpy spy(&m, &NetworkMonitor::networkChanged);

        // Interval grows 10 -> 15 -> 22.5 -> 30 (cap) minutes while nothing changes.
        clock.advance(10 * 60'000);
        QCOMPARE(probes, 2);
        QCOMPARE(m.currentProbeIntervalMs(), 15 * 60'000);
        clock.advance(15 * 60'000);
        QCOMPARE(m.currentProbeIntervalMs(), 22 * 60'000 + 30'000);
        clock.advance(22 * 60'000 + 30'000);
        QCOMPARE(m.currentProbeIntervalMs(), 30 * 60'000);
        clock.advance(30 * 60'000);
        QCOMPARE(m.currentProbeIntervalMs(), 30 * 60'000);
        QCOMPARE(spy.size(), 0);

        route = true;
        m.recheck();
        QCOMPARE(m.network(), Sync::Network::Online);
        QCOMPARE(spy.size(), 1);
        QCOMPARE(m.currentProbeIntervalMs(), 10 * 60'000);
    }

    void defaultRouteProbeRuns()
    {
        // Only checks that reading /proc works without crashing; the result depends on the machine.
        Q_UNUSED(NetworkMonitor::hasDefaultRoute());
    }

    // ---- AddressBook ----

    void addressBookLookup()
    {
        QStandardItemModel model;
        auto add = [&](const QString &name, const QStringList &numbers) {
            auto *item = new QStandardItem(name);
            item->setData(numbers, Qt::UserRole + 4);
            item->setData(QUrl(u"image://kpeople-avatar/"_s + name), Qt::UserRole + 5);
            item->setData(QString(u"vcard:/"_s + name), Qt::UserRole);
            model.appendRow(item);
        };
        add(u"Alice"_s, {u"+49 151 1111111"_s, u"030 2222222"_s});
        add(u"Bob"_s, {u"0049 160 3333333"_s});
        add(u"Nobody"_s, {});

        AddressBook book;
        QSignalSpy changed(&book, &AddressBook::changed);
        book.setDefaultCallingCode(u"+49"_s);
        book.setSourceModel(&model);
        // Nothing is read without consent.
        QTest::qWait(10);
        QCOMPARE(book.size(), 0);

        book.setEnabled(true);
        QTRY_COMPARE(book.size(), 3);
        QCOMPARE(book.nameFor(u"+491511111111"_s), u"Alice"_s);
        QCOMPARE(book.nameFor(u"+49302222222"_s), u"Alice"_s);
        QCOMPARE(book.nameFor(u"+491603333333"_s), u"Bob"_s);
        QVERIFY(book.nameFor(u"+4900000000"_s).isEmpty());

        // Entries: one per number, sorted by name, then number.
        const auto entries = book.entries();
        QCOMPARE(entries.size(), 3);
        QCOMPARE(entries.at(0).name, u"Alice"_s);
        QCOMPARE(entries.at(0).number, u"+491511111111"_s);
        QCOMPARE(entries.at(1).number, u"+49302222222"_s);
        QCOMPARE(entries.at(2).name, u"Bob"_s);
        QCOMPARE(entries.at(2).personUri, u"vcard:/Bob"_s);

        // Photos: only real images count, not icons.
        QVERIFY(!book.hasPhoto(u"+491603333333"_s));
        QImage photo(8, 8, QImage::Format_RGB32);
        photo.fill(Qt::red);
        model.item(1)->setData(photo, Qt::DecorationRole);
        model.item(0)->setData(QIcon::fromTheme(u"user"_s), Qt::DecorationRole);
        QTRY_VERIFY(book.hasPhoto(u"+491603333333"_s));
        QCOMPARE(book.photoImage(u"+491603333333"_s).pixel(0, 0), QColor(Qt::red).rgb());
        QVERIFY(!book.hasPhoto(u"+491511111111"_s));

        model.item(1)->setText(u"Robert"_s);
        QTRY_COMPARE(book.nameFor(u"+491603333333"_s), u"Robert"_s);

        book.setEnabled(false);
        QCOMPARE(book.size(), 0);
        QVERIFY(book.nameFor(u"+491511111111"_s).isEmpty());
    }
};

QTEST_MAIN(TestPlatformUtils)
#include "test_platformutils.moc"

// SPDX-License-Identifier: AGPL-3.0-or-later
// Measures the phone book with thousands of entries: time until it is read, longest time the event loop stands still,
// searching, and the list of "New chat" (ContactModel). Not part of ctest. Usage:
//   bench_addressbook [people]               a plain model stands in for KPeople
//   XDG_DATA_HOME=<dir> bench_addressbook --kpeople   the real KPeople with the contacts of <dir>/kpeoplevcard
#include "ContactModel.h"
#include "Fakes.h"
#include "SigmoModels.h"
#include "platform/AddressBook.h"
#include "platform/ContactDirectory.h"

#include <QElapsedTimer>
#include <QEventLoop>
#include <QFile>
#include <QGuiApplication>
#include <QImage>
#include <QJsonArray>
#include <QSignalSpy>
#include <QStandardItemModel>
#include <QTest>
#include <QTimer>

#include <algorithm>
#include <cstdio>

using namespace Qt::StringLiterals;

namespace
{
double ms(const QElapsedTimer &t)
{
    return double(t.nsecsElapsed()) / 1e6;
}

template<typename F>
void measure(const char *what, F f)
{
    double worst = 0;
    qsizetype rows = 0;
    for (int i = 0; i < 5; ++i) {
        QElapsedTimer t;
        t.start();
        rows = f();
        worst = std::max(worst, ms(t));
    }
    std::printf("%-46s %8.2f ms   (%lld rows)\n", what, worst, static_cast<long long>(rows));
}

// Time until the phone book reports a change, and the longest piece of work on the way.
template<typename F>
void untilChanged(const char *what, AddressBook &book, F f)
{
    double gap = 0;
    QElapsedTimer last;
    QTimer tick;
    QObject::connect(&tick, &QTimer::timeout, &tick, [&] {
        gap = std::max(gap, ms(last));
        last.restart();
    });
    QElapsedTimer total;
    QSignalSpy changed(&book, &AddressBook::changed);
    last.start();
    total.start();
    tick.start(0);
    f();
    if (changed.isEmpty() && !changed.wait(20000)) {
        std::printf("%-46s no change reported\n", what);
        return;
    }
    const double whole = ms(total);
    gap = std::max(gap, ms(last));
    std::printf("%-46s %8.2f ms   longest piece %.2f ms\n", what, whole, gap);
    QTest::qWait(50);
}
}

int main(int argc, char **argv)
{
    QGuiApplication app(argc, argv);
    const bool real = argc > 1 && QByteArray(argv[1]) == "--kpeople";
    if (real && !qEnvironmentVariableIsSet("XDG_DATA_HOME")) {
        std::printf("set XDG_DATA_HOME, the contacts of this user are not for measuring\n");
        return 1;
    }
    const int people = argc > 1 && !real ? QByteArray(argv[1]).toInt() : 5000;
    const QStringList first{u"Anna"_s, u"Björn"_s, u"Çem"_s, u"Dörte"_s, u"Émile"_s, u"Frieda"_s, u"Gül"_s, u"Hans"_s, u"Ines"_s, u"Jörg"_s};
    const QStringList last{u"Schmidt"_s, u"Müller"_s, u"Öztürk"_s, u"Weiß"_s, u"Hansen"_s, u"Petersen"_s, u"Ångström"_s};
    QStandardItemModel model;
    int numbers = 0;
    for (int i = 0; i < people; ++i) {
        auto *item = new QStandardItem(u"%1 %2 %3"_s.arg(first[(i * 7) % first.size()], last[(i * 3) % last.size()]).arg((i * 7919) % people));
        QStringList list{u"0151 %1-%2"_s.arg(1000 + i / 1000).arg(1000 + i % 1000)};
        if (i % 2 == 0) {
            list << u"+49 (30) %1"_s.arg(2000000 + i);
        }
        if (i % 5 == 0) {
            list << u"0049 160/%1"_s.arg(3000000 + i);
        }
        numbers += int(list.size());
        item->setData(list, Qt::UserRole + 4);
        item->setData(QString(u"vcard:/%1"_s.arg(i)), Qt::UserRole);
        model.appendRow(item);
    }
    QStringList log;
    FakeCore core(&log);
    QJsonArray contacts;
    for (int i = 0; i < 300; ++i) {
        contacts.append(QJsonObject{{u"aci"_s, QString::number(1000 + i)}, {u"name"_s, u"Person %1"_s.arg(i)},
                                    {u"number"_s, u"+49151%1%2"_s.arg(1000).arg(1000 + i * 3)}, {u"is_contact"_s, true}});
    }
    core.queryReplies.insert(u"contacts"_s, contacts);
    core.queryReplies.insert(u"account"_s, QJsonObject{{u"number"_s, u"+4915100000001"_s}});

    std::printf("%d people with %d numbers in the phone book, 300 Signal contacts\n", people, numbers);
    AddressBook book;
    if (!real) {
        book.setSourceModel(&model);
    }
    ContactDirectory dir(&core, &book);
    SigmoModels::initialize(&core, &dir);
    QTest::qWait(50);
    std::printf("%s\n", real ? "source: KPeople, vCard files" : "source: plain model");
    {
        QList<double> pieces;
        QElapsedTimer last;
        QElapsedTimer total;
        QTimer tick;
        QObject::connect(&tick, &QTimer::timeout, &tick, [&] {
            pieces << ms(last);
            last.restart();
        });
        QEventLoop loop;
        QObject::connect(&book, &AddressBook::changed, &loop, [&] {
            if (book.size() == numbers) {
                loop.quit();
            }
        });
        QTimer::singleShot(60000, &loop, &QEventLoop::quit);
        total.start();
        last.start();
        book.setEnabled(true);
        pieces << ms(last);
        std::printf("%-46s %8.2f ms\n", "setEnabled", pieces.last());
        last.restart();
        // Read when needed: the first look-up.
        (void)book.nameFor(u"+4930000000"_s);
        tick.start(0);
        loop.exec();
        pieces << ms(last);
        std::printf("%-46s %8.2f ms   ", "read the phone book", ms(total));
        std::sort(pieces.begin(), pieces.end(), std::greater());
        std::printf("longest pieces %.2f %.2f %.2f ms\n", pieces.value(0), pieces.value(1), pieces.value(2));
        if (book.size() != numbers) {
            std::printf("only %d numbers read\n", book.size());
            return 1;
        }
        QTest::qWait(20);
    }
    if (real) {
        const QString file = qEnvironmentVariable("XDG_DATA_HOME") + u"/kpeoplevcard/17.vcf"_s;
        QFile f(file);
        if (f.open(QIODevice::ReadWrite)) {
            const QByteArray old = f.readAll();
            untilChanged("one person's file written", book, [&] {
                f.resize(0);
                f.seek(0);
                f.write(QByteArray(old).replace("FN:", "FN:Neu "));
                f.flush();
            });
            f.resize(0);
            f.seek(0);
            f.write(old);
            f.flush();
            QTest::qWait(500);
        }
    } else {
        untilChanged("one person renamed", book, [&] { model.item(people / 2)->setText(u"Zoë Neu"_s); });
        untilChanged("one person added", book, [&] { model.insertRow(3, new QStandardItem(u"Neu"_s)); });
    }
    measure("phoneBookEntries, first and again", [&] { return dir.phoneBookEntries({}, true).size(); });
    for (const QString &f : {u"m"_s, u"mü"_s, u"müll"_s, u"xyz"_s, u"0151 10"_s, u""_s}) {
        measure(qPrintable(u"phoneBookEntries \"%1\""_s.arg(f)), [&] { return dir.phoneBookEntries(f, true).size(); });
    }
    // Before the pictures are asked for below: KPeople keeps those it has loaded.
    ContactModel *list = nullptr;
    measure("ContactModel, new and again", [&] {
        list = new ContactModel(&app);
        list->setProperty("includePhoneBook", true);
        return qsizetype(list->rowCount());
    });
    measure("ContactModel, 20 rows drawn", [&] {
        qsizetype pictures = 0;
        for (int i = 0; i < 20; ++i) {
            pictures += list->index(list->contactCount() + i).data(ContactModel::AvatarRole).toString().isEmpty() ? 0 : 1;
        }
        return pictures;
    });
    measure("8200 x phoneBookPhotoUrl", [&] {
        qsizetype hits = 0;
        for (const AddressBook::Entry &e : book.entries()) {
            hits += dir.phoneBookPhotoUrl(e.number).isEmpty() ? 0 : 1;
        }
        return hits;
    });
    measure("7500 x nameFor", [&] {
        qsizetype hits = 0;
        for (int i = 0; i < 7500; ++i) {
            hits += book.nameFor(u"+49302%1"_s.arg(i, 6, 10, u'0')).isEmpty() ? 0 : 1;
        }
        return hits;
    });
    return 0;
}

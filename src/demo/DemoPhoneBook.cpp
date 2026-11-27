// SPDX-License-Identifier: AGPL-3.0-or-later
#include "DemoPhoneBook.h"

#include "MockImages.h"

#include <QDir>
#include <QImage>
#include <QStandardItemModel>

using namespace Qt::StringLiterals;

namespace DemoPhoneBook
{
QAbstractItemModel *create(const QString &imageDir, QObject *parent)
{
    QDir().mkpath(imageDir);
    auto *model = new QStandardItemModel(parent);
    int seed = 100;
    auto add = [&](const QString &name, const QStringList &numbers, bool photo = false, QColor a = {}, QColor b = {}) {
        auto *item = new QStandardItem(name);
        item->setData(numbers, Qt::UserRole + 4);
        item->setData(QString(u"vcard:/mock/"_s + QString::number(seed)), Qt::UserRole);
        if (photo) {
            const QString path = imageDir + u"/phonebook-%1.png"_s.arg(seed);
            MockImages::avatar(path, MockImages::Avatar::Portrait, a, b, seed);
            item->setData(QImage(path), Qt::DecorationRole);
        }
        ++seed;
        model->appendRow(item);
    };
    // Signal contacts: a different name, a photo for contacts without profile picture, a name for one without.
    add(u"Mama"_s, {u"+49 151 00000109"_s});
    add(u"Ben Schulz"_s, {u"0151 00000104"_s}, true, QColor(0xb5, 0xc9, 0xe8), QColor(0x4a, 0x5f, 0x8a));
    add(u"Paul Neumann"_s, {u"+4915100000112"_s}, true, QColor(0xe8, 0xc9, 0xa5), QColor(0x8a, 0x5f, 0x3a));
    add(u"Kai Richter"_s, {u"+4915100000114"_s});
    // Not (yet) known as Signal contacts.
    add(u"Oma Gerda"_s, {u"030 1234567"_s});
    add(u"Dr. Krüger Zahnarztpraxis"_s, {u"040 5550101"_s});
    add(u"Fahrradwerkstatt Speiche"_s, {u"0511 404404"_s});
    add(u"Greta Lindqvist"_s, {u"+46 70 1234567"_s}, true, QColor(0xf0, 0xd8, 0xa0), QColor(0xb0, 0x60, 0x50));
    add(u"Nora Albrecht"_s, {u"0176 22233344"_s, u"030 9876543"_s});
    add(u"Yusuf Demir"_s, {u"0172 5556667"_s}, true, QColor(0xa0, 0xd0, 0xc8), QColor(0x30, 0x70, 0x80));
    add(u"Ohne Nummer"_s, {});
    return model;
}
}

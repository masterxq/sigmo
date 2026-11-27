// SPDX-License-Identifier: AGPL-3.0-or-later
#include "DemoPhoneBook.h"

#include <QImage>
#include <QLinearGradient>
#include <QPainter>
#include <QPainterPath>
#include <QRadialGradient>
#include <QRandomGenerator>
#include <QStandardItemModel>

using namespace Qt::StringLiterals;

namespace
{
// A head-and-shoulders silhouette on a gradient from a to b; seed varies skin, hair and shirt.
QImage portrait(const QColor &a, const QColor &b, int seed)
{
    const int s = 256;
    QImage img(s, s, QImage::Format_ARGB32_Premultiplied);
    QPainter p(&img);
    p.setRenderHint(QPainter::Antialiasing);
    QRandomGenerator rng(seed);
    QLinearGradient bg(0, 0, s, s);
    bg.setColorAt(0, a);
    bg.setColorAt(1, b);
    p.fillRect(img.rect(), bg);
    QRadialGradient glow(s * 0.7, s * 0.25, s * 0.6);
    glow.setColorAt(0, QColor(255, 255, 255, 90));
    glow.setColorAt(1, QColor(255, 255, 255, 0));
    p.fillRect(img.rect(), glow);
    const QColor skin = QColor::fromHsv(20 + rng.bounded(15), 70 + rng.bounded(60), 150 + rng.bounded(80));
    const QColor hair = QColor::fromHsv(20 + rng.bounded(20), 120 + rng.bounded(100), 40 + rng.bounded(90));
    const QColor shirt = QColor::fromHsv(rng.bounded(360), 90 + rng.bounded(100), 90 + rng.bounded(120));
    QPainterPath body;
    body.moveTo(s * 0.12, s);
    body.cubicTo(s * 0.14, s * 0.72, s * 0.32, s * 0.66, s * 0.5, s * 0.66);
    body.cubicTo(s * 0.68, s * 0.66, s * 0.86, s * 0.72, s * 0.88, s);
    body.closeSubpath();
    p.fillPath(body, shirt);
    p.fillRect(QRectF(s * 0.43, s * 0.52, s * 0.14, s * 0.16), skin.darker(110));
    p.setPen(Qt::NoPen);
    p.setBrush(hair);
    p.drawEllipse(QPointF(s * 0.5, s * 0.38), s * 0.2, s * 0.21);
    p.setBrush(skin);
    p.drawEllipse(QPointF(s * 0.5, s * 0.42), s * 0.155, s * 0.18);
    p.setBrush(hair);
    QPainterPath fringe;
    fringe.moveTo(s * 0.33, s * 0.38);
    fringe.cubicTo(s * 0.36, s * 0.2, s * 0.64, s * 0.18, s * 0.67, s * 0.38);
    fringe.cubicTo(s * 0.6, s * 0.29, s * 0.42, s * 0.28, s * 0.33, s * 0.38);
    p.drawPath(fringe);
    return img;
}
}

namespace DemoPhoneBook
{
QAbstractItemModel *create(QObject *parent)
{
    auto *model = new QStandardItemModel(parent);
    int seed = 100;
    auto add = [&](const QString &name, const QStringList &numbers, bool photo = false, QColor a = {}, QColor b = {}) {
        auto *item = new QStandardItem(name);
        item->setData(numbers, Qt::UserRole + 4);
        item->setData(QString(u"vcard:/demo/"_s + QString::number(seed)), Qt::UserRole);
        if (photo) {
            item->setData(portrait(a, b, seed), Qt::DecorationRole);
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

// SPDX-License-Identifier: AGPL-3.0-or-later
#include "MockImages.h"

#include <QImage>
#include <QLinearGradient>
#include <QFile>
#include <QImageWriter>
#include <QPainter>
#include <QPainterPath>
#include <QRadialGradient>
#include <QRandomGenerator>

#include <cmath>

namespace MockImages
{
namespace
{
void mountains(QPainter &p, int w, int h, QRandomGenerator &rng, const QColor &color, double base, double amp)
{
    QPainterPath path;
    path.moveTo(0, h);
    const int steps = 7;
    for (int i = 0; i <= steps; ++i) {
        const double x = double(w) * i / steps;
        const double y = h * base - h * amp * rng.bounded(1.0);
        path.lineTo(x, y);
    }
    path.lineTo(w, h);
    path.closeSubpath();
    p.fillPath(path, color);
}

void tree(QPainter &p, double x, double baseY, double size, const QColor &c)
{
    QPainterPath t;
    for (int i = 0; i < 3; ++i) {
        const double top = baseY - size * (1.0 - i * 0.22);
        const double width = size * (0.25 + i * 0.12);
        t.moveTo(x, top);
        t.lineTo(x - width, top + size * 0.45);
        t.lineTo(x + width, top + size * 0.45);
        t.closeSubpath();
    }
    p.fillPath(t, c);
    p.fillRect(QRectF(x - size * 0.04, baseY - size * 0.1, size * 0.08, size * 0.14), c.darker(130));
}
}

bool avatar(const QString &path, Avatar kind, const QColor &a, const QColor &b, int seed)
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

    switch (kind) {
    case Avatar::Portrait: {
        // Soft background light, then a head-and-shoulders silhouette.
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
        break;
    }
    case Avatar::Bokeh:
        for (int i = 0; i < 28; ++i) {
            const double r = 10 + rng.bounded(40);
            QColor c = QColor::fromHsv((a.hsvHue() + rng.bounded(80)) % 360, 60 + rng.bounded(80), 255, 40 + rng.bounded(90));
            p.setPen(Qt::NoPen);
            p.setBrush(c);
            p.drawEllipse(QPointF(rng.bounded(s), rng.bounded(s)), r, r);
        }
        break;
    case Avatar::Mountains: {
        QRadialGradient sun(s * 0.72, s * 0.3, s * 0.12);
        sun.setColorAt(0, QColor(255, 244, 200));
        sun.setColorAt(1, QColor(255, 220, 150, 0));
        p.fillRect(img.rect(), sun);
        mountains(p, s, s, rng, QColor(255, 255, 255, 70), 0.62, 0.3);
        mountains(p, s, s, rng, QColor(20, 40, 60, 120), 0.78, 0.25);
        mountains(p, s, s, rng, QColor(10, 25, 35, 190), 0.92, 0.15);
        break;
    }
    case Avatar::Leaf: {
        p.translate(s / 2.0, s / 2.0);
        p.rotate(-30 + rng.bounded(60));
        QPainterPath leaf;
        leaf.moveTo(0, -s * 0.36);
        leaf.cubicTo(s * 0.3, -s * 0.2, s * 0.26, s * 0.2, 0, s * 0.36);
        leaf.cubicTo(-s * 0.26, s * 0.2, -s * 0.3, -s * 0.2, 0, -s * 0.36);
        p.fillPath(leaf, QColor(255, 255, 255, 210));
        p.setPen(QPen(b, 4));
        p.drawLine(QPointF(0, -s * 0.3), QPointF(0, s * 0.3));
        break;
    }
    case Avatar::Sun: {
        p.setPen(Qt::NoPen);
        for (int i = 0; i < 5; ++i) {
            p.setBrush(QColor(255, 255, 255, 30 + i * 25));
            p.drawEllipse(QPointF(s * 0.5, s * 0.55), s * (0.42 - i * 0.07), s * (0.42 - i * 0.07));
        }
        break;
    }
    }
    p.end();
    return img.save(path, "PNG");
}

bool photo(const QString &path, Photo kind, int w, int h, int seed)
{
    QImage img(w, h, QImage::Format_RGB32);
    QPainter p(&img);
    p.setRenderHint(QPainter::Antialiasing);
    QRandomGenerator rng(seed);
    switch (kind) {
    case Photo::Lake: {
        QLinearGradient sky(0, 0, 0, h * 0.6);
        sky.setColorAt(0, QColor(70, 130, 200));
        sky.setColorAt(1, QColor(190, 220, 240));
        p.fillRect(0, 0, w, h, sky);
        p.setPen(Qt::NoPen);
        p.setBrush(QColor(255, 255, 255, 200));
        for (int i = 0; i < 4; ++i) {
            const double cx = rng.bounded(w), cy = h * (0.1 + rng.bounded(0.25));
            for (int j = 0; j < 4; ++j)
                p.drawEllipse(QPointF(cx + j * w * 0.03, cy + (j % 2) * h * 0.01), w * 0.04, h * 0.035);
        }
        mountains(p, w, h, rng, QColor(110, 130, 150), 0.5, 0.22);
        mountains(p, w, h, rng, QColor(60, 95, 70), 0.6, 0.1);
        QLinearGradient water(0, h * 0.62, 0, h);
        water.setColorAt(0, QColor(80, 140, 170));
        water.setColorAt(1, QColor(30, 70, 100));
        p.fillRect(QRectF(0, h * 0.62, w, h * 0.38), water);
        p.setPen(QPen(QColor(255, 255, 255, 60), 2));
        for (int i = 0; i < 30; ++i) {
            const double y = h * (0.65 + rng.bounded(0.33)), x = rng.bounded(w);
            p.drawLine(QPointF(x, y), QPointF(x + w * 0.05, y));
        }
        break;
    }
    case Photo::Forest: {
        QLinearGradient sky(0, 0, 0, h);
        sky.setColorAt(0, QColor(220, 230, 200));
        sky.setColorAt(1, QColor(120, 160, 110));
        p.fillRect(0, 0, w, h, sky);
        for (int layer = 0; layer < 3; ++layer) {
            const QColor c = QColor(40 + layer * -10, 90 - layer * 20, 50 - layer * 10);
            for (int i = 0; i < 9; ++i) {
                const double x = rng.bounded(w);
                const double size = h * (0.3 + layer * 0.15 + rng.bounded(0.1));
                tree(p, x, h * (0.7 + layer * 0.12), size, c);
            }
        }
        p.fillRect(QRectF(0, h * 0.94, w, h * 0.06), QColor(70, 60, 40));
        break;
    }
    case Photo::Sunset: {
        QLinearGradient sky(0, 0, 0, h);
        sky.setColorAt(0, QColor(60, 40, 110));
        sky.setColorAt(0.45, QColor(230, 110, 90));
        sky.setColorAt(0.7, QColor(255, 190, 110));
        sky.setColorAt(1, QColor(255, 220, 160));
        p.fillRect(0, 0, w, h, sky);
        p.setPen(Qt::NoPen);
        p.setBrush(QColor(255, 236, 180));
        p.drawEllipse(QPointF(w * 0.5, h * 0.66), w * 0.09, w * 0.09);
        mountains(p, w, h, rng, QColor(70, 40, 70), 0.75, 0.12);
        p.fillRect(QRectF(0, h * 0.8, w, h * 0.2), QColor(40, 25, 50));
        break;
    }
    case Photo::Food: {
        p.fillRect(0, 0, w, h, QColor(120, 85, 60));
        p.setPen(QPen(QColor(100, 70, 50), 3));
        for (int x = 0; x < w; x += w / 9)
            p.drawLine(x, 0, x + w / 20, h);
        p.setPen(Qt::NoPen);
        p.setBrush(QColor(245, 245, 240));
        p.drawEllipse(QPointF(w * 0.5, h * 0.5), h * 0.4, h * 0.4);
        p.setBrush(QColor(225, 225, 220));
        p.drawEllipse(QPointF(w * 0.5, h * 0.5), h * 0.3, h * 0.3);
        const QColor colors[] = {QColor(220, 60, 50), QColor(90, 160, 60), QColor(250, 200, 60), QColor(240, 140, 50)};
        for (int i = 0; i < 26; ++i) {
            p.setBrush(colors[rng.bounded(4)]);
            const double a = rng.bounded(6.283), r = rng.bounded(h * 0.24);
            p.drawEllipse(QPointF(w * 0.5 + r * std::cos(a), h * 0.5 + r * std::sin(a)), h * 0.03, h * 0.03);
        }
        break;
    }
    case Photo::City: {
        QLinearGradient sky(0, 0, 0, h);
        sky.setColorAt(0, QColor(20, 30, 70));
        sky.setColorAt(1, QColor(90, 70, 130));
        p.fillRect(0, 0, w, h, sky);
        double x = 0;
        while (x < w) {
            const double bw = w * (0.05 + rng.bounded(0.07));
            const double bh = h * (0.25 + rng.bounded(0.45));
            p.fillRect(QRectF(x, h - bh, bw - 3, bh), QColor(25, 25, 45));
            for (double wy = h - bh + 10; wy < h - 10; wy += 16)
                for (double wx = x + 6; wx < x + bw - 12; wx += 12)
                    if (rng.bounded(3) == 0)
                        p.fillRect(QRectF(wx, wy, 5, 7), QColor(255, 220, 140));
            x += bw;
        }
        break;
    }
    }
    p.end();
    return img.save(path, "JPG", 88);
}

QString sticker(const QString &basePath, const QColor &color)
{
    const int s = 512;
    QImage img(s, s, QImage::Format_ARGB32_Premultiplied);
    img.fill(Qt::transparent);
    QPainter p(&img);
    p.setRenderHint(QPainter::Antialiasing);
    // white sticker outline, face, eyes, smile
    p.setPen(Qt::NoPen);
    p.setBrush(Qt::white);
    p.drawEllipse(QRectF(16, 16, s - 32, s - 32));
    p.setBrush(color);
    p.drawEllipse(QRectF(40, 40, s - 80, s - 80));
    p.setBrush(QColor(40, 30, 30));
    p.drawEllipse(QRectF(s * 0.32, s * 0.34, s * 0.09, s * 0.13));
    p.drawEllipse(QRectF(s * 0.59, s * 0.34, s * 0.09, s * 0.13));
    QPen smile(QColor(40, 30, 30), s * 0.04, Qt::SolidLine, Qt::RoundCap);
    p.setPen(smile);
    p.setBrush(Qt::NoBrush);
    p.drawArc(QRectF(s * 0.28, s * 0.38, s * 0.44, s * 0.36), 200 * 16, 140 * 16);
    p.end();
    if (QImageWriter::supportedImageFormats().contains("webp")) {
        const QString path = basePath + QStringLiteral(".webp");
        if (img.save(path, "WEBP", 90))
            return path;
    }
    const QString path = basePath + QStringLiteral(".png");
    return img.save(path, "PNG") ? path : QString();
}

bool voice(const QString &path, int milliseconds, int seed)
{
    const int rate = 16000;
    const int samples = rate * milliseconds / 1000;
    QByteArray pcm;
    pcm.resize(samples * 2);
    QRandomGenerator rng(seed);
    double freq = 180 + rng.bounded(80);
    for (int i = 0; i < samples; ++i) {
        if (i % (rate / 4) == 0)
            freq = 150 + rng.bounded(150);
        const double t = double(i) / rate;
        // syllable-like envelope
        const double env = 0.5 * (1 - std::cos(2 * M_PI * std::fmod(t, 0.25) / 0.25));
        const qint16 v = qint16(9000 * env * std::sin(2 * M_PI * freq * t));
        pcm[2 * i] = char(v & 0xff);
        pcm[2 * i + 1] = char((v >> 8) & 0xff);
    }
    QFile f(path);
    if (!f.open(QIODevice::WriteOnly))
        return false;
    auto u32 = [&](quint32 v) { const char b[4] = {char(v), char(v >> 8), char(v >> 16), char(v >> 24)}; f.write(b, 4); };
    auto u16 = [&](quint16 v) { const char b[2] = {char(v), char(v >> 8)}; f.write(b, 2); };
    f.write("RIFF");
    u32(36 + quint32(pcm.size()));
    f.write("WAVEfmt ");
    u32(16);
    u16(1); // PCM
    u16(1); // mono
    u32(rate);
    u32(rate * 2);
    u16(2);
    u16(16);
    f.write("data");
    u32(quint32(pcm.size()));
    f.write(pcm);
    return true;
}
}

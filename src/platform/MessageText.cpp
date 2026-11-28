// SPDX-License-Identifier: AGPL-3.0-or-later
#include "MessageText.h"

#include <KLocalizedString>
#include <QDateTime>
#include <QRegularExpression>
#include <QVariantMap>

#include <algorithm>

using namespace Qt::StringLiterals;

bool MessageText::isMuted(qint64 mutedUntil)
{
    return mutedUntil < 0 || mutedUntil > QDateTime::currentMSecsSinceEpoch();
}

QString MessageText::snippet(const QString &text)
{
    static const QRegularExpression mime(u"^(application|audio|font|image|message|model|multipart|text|video)/[A-Za-z0-9.+_-]+$"_s);
    if (text.size() >= 128 || !mime.match(text).hasMatch()) {
        return text;
    }
    const QString type = text.section(u'/', 0, 0);
    if (text == "image/webp"_L1) {
        return i18nc("last message is a sticker", "Sticker");
    }
    if (text == "image/gif"_L1) {
        return i18nc("last message is an animation", "GIF");
    }
    if (type == "image"_L1) {
        return i18nc("last message is a picture", "📷 Photo");
    }
    if (type == "video"_L1) {
        return i18nc("last message is a video", "🎥 Video");
    }
    if (text == "audio/aac"_L1) {
        return i18nc("last message is a voice message", "🎤 Voice message");
    }
    if (type == "audio"_L1) {
        return i18nc("last message is an audio file", "🎵 Audio");
    }
    return i18nc("last message is a file", "📎 File");
}

MessageText::DisplayText MessageText::displayText(const QString &body, const QVariantList &mentions, const QVariantList &styles,
                                                  const NameOf &nameOf)
{
    struct Span {
        qsizetype start, end, newStart, newEnd;
        QString aci;
    };
    QList<Span> spans;
    for (const QVariant &v : mentions) {
        const QVariantMap m = v.toMap();
        const qsizetype start = m.value(u"start"_s).toLongLong();
        const qsizetype end = start + m.value(u"length"_s).toLongLong();
        const QString aci = m.value(u"aci"_s).toString();
        if (start < 0 || end <= start || end > body.size() || aci.isEmpty()) {
            continue;
        }
        spans.append({start, end, 0, 0, aci});
    }
    std::sort(spans.begin(), spans.end(), [](const Span &a, const Span &b) { return a.start < b.start; });

    DisplayText out;
    qsizetype pos = 0;
    for (Span &s : spans) {
        if (s.start < pos) {
            s.end = -1; // overlaps the previous one
            continue;
        }
        out.text += body.mid(pos, s.start - pos);
        s.newStart = out.text.size();
        out.text += u'@' + nameOf(s.aci);
        s.newEnd = out.text.size();
        pos = s.end;
        out.mentions.append(QVariantMap{{u"start"_s, s.newStart}, {u"length"_s, s.newEnd - s.newStart}, {u"aci"_s, s.aci}});
    }
    out.text += body.mid(pos);

    // A position of the original text in the new one; inside a mention it snaps to the mention's edge.
    const auto map = [&spans](qsizetype p, bool isEnd) {
        qsizetype delta = 0;
        for (const Span &s : spans) {
            if (s.end < 0) {
                continue; // dropped, overlapped an earlier mention
            }
            if (p <= s.start) {
                break; // sorted: the rest lie behind p
            }
            if (p < s.end) {
                return isEnd ? s.newEnd : s.newStart;
            }
            delta += (s.newEnd - s.newStart) - (s.end - s.start);
        }
        return p + delta;
    };
    for (const QVariant &v : styles) {
        QVariantMap m = v.toMap();
        const qsizetype start = m.value(u"start"_s).toLongLong();
        const qsizetype end = start + m.value(u"length"_s).toLongLong();
        if (start < 0 || end <= start || end > body.size()) {
            continue;
        }
        const qsizetype a = map(start, false), b = map(end, true);
        m.insert(u"start"_s, a);
        m.insert(u"length"_s, b - a);
        out.styles.append(m);
    }
    return out;
}

QString MessageText::snippet(const QString &text, const QString &kind, const QVariantList &mentions, const NameOf &nameOf)
{
    const QString plain = mentions.isEmpty() ? text : displayText(text, mentions, {}, nameOf).text;
    static const QRegularExpression mime(u"^[a-z]+/[A-Za-z0-9.+_-]+$"_s);
    const bool isMime = mime.match(plain).hasMatch();
    if (kind == "sticker"_L1) {
        return i18nc("last message is a sticker", "Sticker");
    }
    if (kind == "view_once"_L1) {
        if (plain.startsWith("image/"_L1)) {
            return i18nc("last message is a photo that can be seen once", "📷 View-once photo");
        }
        if (plain.startsWith("video/"_L1)) {
            return i18nc("last message is a video that can be seen once", "🎥 View-once video");
        }
        return i18nc("last message is media that can be seen once", "View-once media");
    }
    if (kind == "poll"_L1) {
        return i18nc("last message is a poll, %1 its question", "📊 Poll: %1", plain);
    }
    if (kind == "story"_L1) {
        return plain.isEmpty() || isMime ? i18nc("last message is a story", "Story") : i18nc("last message is a story, %1 its text", "Story: %1", plain);
    }
    if (kind == "story_reply"_L1 && plain.isEmpty()) {
        return i18nc("last message is a reaction to a story", "Reacted to a story");
    }
    if (kind == "contact"_L1) {
        return i18nc("last message is a shared contact, %1 its name", "👤 Contact: %1", plain);
    }
    return snippet(plain);
}

// SPDX-License-Identifier: AGPL-3.0-or-later
#include "MessageText.h"

#include <KLocalizedString>
#include <QDateTime>
#include <QRegularExpression>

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

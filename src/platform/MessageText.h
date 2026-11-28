// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QString>
#include <QVariantList>
#include <QtGlobal>

#include <functional>

// Short texts and facts about messages and chats, shared by the chat list, the tray and the notifications.
namespace MessageText
{
// A chat is muted while muted_until is -1 (always) or in the future.
bool isMuted(qint64 mutedUntil);

// The core sends the MIME type of the first attachment instead of text when a message has none (thread
// last_snippet, notify body): "image/jpeg" -> "📷 Photo". Other text is returned unchanged.
QString snippet(const QString &bodyOrMime);

// Name of a person for a mention ("Mia Hoffmann", shown as "@Mia Hoffmann").
using NameOf = std::function<QString(const QString &aci)>;

// A message text for display. Signal sends a mention as U+FFFC with a range ({start, length, aci}); here each
// becomes "@Name", and the ranges of the names and of the text styles ({start, length, style}) move along.
// Offsets are UTF-16 code units, as in Signal and in QString.
struct DisplayText {
    QString text;
    QVariantList mentions;
    QVariantList styles;
};
DisplayText displayText(const QString &body, const QVariantList &mentions, const QVariantList &styles, const NameOf &nameOf);

// The chat list and notification text of a message: thread.last_snippet / notify.body with names for mentions, and
// for content beyond text (kind: sticker, view_once, poll, story, story_reply, contact) a line that says what it is.
QString snippet(const QString &bodyOrMime, const QString &kind, const QVariantList &mentions, const NameOf &nameOf);
}

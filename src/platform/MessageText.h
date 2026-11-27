// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QString>
#include <QtGlobal>

// Short texts and facts about messages and chats, shared by the chat list, the tray and the notifications.
namespace MessageText
{
// A chat is muted while muted_until is -1 (always) or in the future.
bool isMuted(qint64 mutedUntil);

// The core sends the MIME type of the first attachment instead of text when a message has none (thread
// last_snippet, notify body): "image/jpeg" -> "📷 Photo". Other text is returned unchanged.
QString snippet(const QString &bodyOrMime);
}

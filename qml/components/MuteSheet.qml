// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import org.kde.kirigami as Kirigami
import org.sigmo.models

// Mute choices for one chat, the same from the chat list and from the chat details.
ActionSheet {
    id: root

    property string threadId
    property bool muted: false

    function mute(ms) {
        Sigmo.muteThread(threadId, ms < 0 ? -1 : Sigmo.now() + ms);
    }

    title: i18nc("@title", "Mute notifications")
    actions: [
        Kirigami.Action { text: i18nc("@action", "Unmute"); visible: root.muted; icon.name: "notifications"; onTriggered: Sigmo.muteThread(root.threadId, 0) },
        Kirigami.Action { text: i18nc("@action", "For 1 hour"); onTriggered: root.mute(3600000) },
        Kirigami.Action { text: i18nc("@action", "For 8 hours"); onTriggered: root.mute(8 * 3600000) },
        Kirigami.Action { text: i18nc("@action", "For 1 day"); onTriggered: root.mute(24 * 3600000) },
        Kirigami.Action { text: i18nc("@action", "For 1 week"); onTriggered: root.mute(7 * 24 * 3600000) },
        Kirigami.Action { text: i18nc("@action", "Always"); onTriggered: root.mute(-1) }
    ]
}

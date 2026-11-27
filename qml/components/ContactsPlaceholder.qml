// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import org.kde.kirigami as Kirigami
import org.sigmo.models

// Empty contact list: says why (search without match, contacts still coming from the phone, contacts without a
// name hidden) and offers to ask the phone again for its contacts.
Kirigami.PlaceholderMessage {
    id: root

    property bool searching: false
    // Contacts left out because nothing identifies them (no name, number or username).
    property int hiddenCount: 0
    readonly property var sync: Sigmo.initialSync && Sigmo.initialSync.contacts ? Sigmo.initialSync.contacts : ({})
    readonly property bool syncing: sync.state === "requested" || sync.state === "running"

    icon.name: searching ? "search" : "im-user"
    text: searching ? i18n("No matching contacts")
        : syncing ? i18n("Contacts are coming from your phone…")
        : i18n("No contacts yet")
    explanation: {
        const parts = [];
        if (!searching && sync.state === "failed")
            parts.push(i18n("Your phone did not send its contacts: %1", sync.error || i18n("unknown error")));
        else if (!searching && !syncing && !Sigmo.primaryDevice)
            parts.push(i18n("Contacts come from Signal on your phone. Open Signal there once if the list stays empty."));
        if (hiddenCount > 0)
            parts.push(i18np("%1 contact without a name or number is not shown.",
                             "%1 contacts without a name or number are not shown.", hiddenCount));
        if (searching)
            parts.push(i18n("Enter a phone number with country code or a username like name.42 to find someone new."));
        return parts.join("\n\n");
    }
    helpfulAction: Kirigami.Action {
        enabled: !Sigmo.primaryDevice && !root.syncing && !root.searching
        icon.name: "view-refresh"
        text: i18nc("@action:button", "Ask the phone again")
        onTriggered: Sigmo.requestSync("contacts")
    }
}

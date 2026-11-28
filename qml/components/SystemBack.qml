// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick

// Takes part in the system-wide back of the shell (the back button of the Plasma Mobile navigation bar) for a state
// of its own that Kirigami does not know about (a search, a reply being written): while `active`, the shell shows
// "back" instead of "close", and its back emits `triggered`. Popups, dialogs and the layers and columns of the page
// stack take part without this.
//
// Uses Kirigami.BackNavigation (Wayland protocol kde_back_navigation_v1) where the installed Kirigami has it; with
// an older Kirigami this does nothing, and the state is left with the app's own back buttons and Escape as before.
// Place it inside the item whose state it stands for: it takes part only while that is visible.
Item {
    id: root

    property bool active: false
    signal triggered()

    Component.onCompleted: {
        let handler = null;
        try {
            handler = Qt.createQmlObject(`
                import QtQuick
                import org.kde.kirigami as Kirigami
                Item {
                    property bool wanted: false
                    signal back()
                    Kirigami.BackNavigation.enabled: wanted
                    Kirigami.BackNavigation.onTriggered: back()
                }`, root, "SystemBack");
        } catch (e) {
            // Kirigami without system-wide back navigation.
            return;
        }
        handler.wanted = Qt.binding(() => root.active);
        handler.back.connect(root.triggered);
    }
}

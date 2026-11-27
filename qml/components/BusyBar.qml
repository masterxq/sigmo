// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import org.kde.kirigami as Kirigami
import org.sigmo.ui

// Thin running bar for work in progress at the edge of a page or section. Takes no space while not running.
Item {
    id: root

    property bool running: false

    implicitHeight: running ? Math.round(Kirigami.Units.smallSpacing * 0.75) : 0
    clip: true
    visible: running
    Accessible.role: Accessible.ProgressBar
    Accessible.name: i18nc("@info:status", "Working…")

    Rectangle {
        anchors.fill: parent
        color: Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Style.accent, 0.25)
    }
    Rectangle {
        id: bar
        width: root.width / 3
        height: root.height
        color: Style.accent
        NumberAnimation on x {
            running: root.running
            from: -bar.width
            to: root.width
            duration: Kirigami.Units.veryLongDuration * 3
            loops: Animation.Infinite
        }
    }
}

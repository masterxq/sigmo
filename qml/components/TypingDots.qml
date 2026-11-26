// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import org.kde.kirigami as Kirigami

// Three bouncing dots.
Row {
    id: root
    property color color: Kirigami.Theme.disabledTextColor
    property real dotSize: Math.round(Kirigami.Units.gridUnit * 0.4)
    property bool running: visible
    spacing: Math.round(dotSize * 0.6)

    Repeater {
        model: 3
        Rectangle {
            required property int index
            width: root.dotSize
            height: width
            radius: width / 2
            color: root.color
            SequentialAnimation on opacity {
                running: root.running
                loops: Animation.Infinite
                PauseAnimation { duration: index * 160 }
                NumberAnimation { from: 0.3; to: 1; duration: 320 }
                NumberAnimation { from: 1; to: 0.3; duration: 320 }
                PauseAnimation { duration: (2 - index) * 160 }
            }
        }
    }
}

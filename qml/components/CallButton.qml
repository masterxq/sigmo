// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.ui

// Round button of the call page with its label below: hang up and accept in their colors, the toggles (microphone,
// camera) filled while checked. Icons are recolored through their text color, so symbolic ones fit best.
QQC2.AbstractButton {
    id: root

    // Fill of the circle; transparent for a toggle that is off.
    property color color: checked ? "white" : Qt.rgba(1, 1, 1, 0.18)
    property color iconColor: checked ? "black" : "white"
    property real size: Math.round(Kirigami.Units.gridUnit * 3.4)
    // Hang up is the handset of "call" turned down.
    property real iconRotation: 0

    implicitWidth: Math.max(size, label.implicitWidth)
    implicitHeight: size + Kirigami.Units.smallSpacing + label.implicitHeight
    Accessible.name: text
    opacity: enabled ? 1 : 0.4

    contentItem: Item {
        Rectangle {
            id: circle
            anchors.horizontalCenter: parent.horizontalCenter
            width: root.size
            height: width
            radius: width / 2
            color: root.pressed ? Qt.darker(root.color, 1.25) : root.color
            Kirigami.Icon {
                anchors.centerIn: parent
                source: root.icon.name
                color: root.iconColor
                rotation: root.iconRotation
                implicitWidth: Kirigami.Units.iconSizes.smallMedium
                implicitHeight: implicitWidth
            }
        }
        QQC2.Label {
            id: label
            anchors.top: circle.bottom
            anchors.topMargin: Kirigami.Units.smallSpacing
            anchors.horizontalCenter: parent.horizontalCenter
            text: root.text
            color: "white"
            font.pointSize: Style.smallPt
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami
import org.sigmo.ui

// Pill with the number of unread messages; grey when muted.
Rectangle {
    id: root
    property int count
    property bool muted: false

    visible: count > 0
    implicitHeight: Math.round(Kirigami.Units.gridUnit * 1.15)
    implicitWidth: Math.max(implicitHeight, label.implicitWidth + Kirigami.Units.smallSpacing * 2.5)
    radius: height / 2
    color: muted ? Kirigami.ColorUtils.linearInterpolation(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.35)
                 : Style.accent

    QQC2.Label {
        id: label
        anchors.centerIn: parent
        text: root.count > 999 ? "999+" : root.count
        color: "white"
        font.pointSize: Kirigami.Theme.smallFont.pointSize
        font.weight: Font.DemiBold
    }
}

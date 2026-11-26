// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami
import org.sigmo.ui

// Round accent button with a soft shadow.
QQC2.AbstractButton {
    id: root
    implicitWidth: Math.round(Kirigami.Units.gridUnit * 3.2)
    implicitHeight: implicitWidth
    padding: Math.round((implicitWidth - Kirigami.Units.iconSizes.smallMedium) / 2)
    QQC2.ToolTip.visible: hovered && text.length > 0
    QQC2.ToolTip.text: text
    QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay

    background: Kirigami.ShadowedRectangle {
        radius: width / 2
        color: root.pressed ? Style.accentPressed : Style.accent
        shadow.size: Kirigami.Units.largeSpacing
        shadow.yOffset: 2
        shadow.color: Qt.rgba(0, 0, 0, 0.3)
    }
    contentItem: Kirigami.Icon {
        source: root.icon.name
        color: Style.textOnAccent
        isMask: true
        implicitWidth: Kirigami.Units.iconSizes.smallMedium
        implicitHeight: implicitWidth
    }
}

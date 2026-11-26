// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.ui

// Touch-friendly menu: a bottom sheet on narrow windows, a floating card on wide ones. Optional header
// content (e.g. a reaction bar) above a list of Kirigami.Actions.
QQC2.Popup {
    id: root

    property string title
    property list<Kirigami.Action> actions
    property alias header: headerSlot.data
    readonly property bool sheet: (parent ? parent.width : 0) < Kirigami.Units.gridUnit * 30

    parent: QQC2.Overlay.overlay
    modal: true
    dim: true
    focus: true
    padding: 0
    width: sheet ? parent.width : Math.min(parent.width - Kirigami.Units.gridUnit * 2, Kirigami.Units.gridUnit * 22)
    x: sheet ? 0 : Math.round((parent.width - width) / 2)
    y: sheet ? parent.height - height : Math.round((parent.height - height) / 2)
    height: Math.min(implicitHeight, parent.height - Kirigami.Units.gridUnit * 2)
    closePolicy: QQC2.Popup.CloseOnEscape | QQC2.Popup.CloseOnPressOutside

    QQC2.Overlay.modal: Rectangle {
        color: Qt.rgba(0, 0, 0, 0.4)
    }

    enter: Transition {
        NumberAnimation { property: "opacity"; from: 0; to: 1; duration: Kirigami.Units.shortDuration }
    }
    exit: Transition {
        NumberAnimation { property: "opacity"; from: 1; to: 0; duration: Kirigami.Units.shortDuration }
    }

    background: Kirigami.ShadowedRectangle {
        Kirigami.Theme.colorSet: Kirigami.Theme.View
        Kirigami.Theme.inherit: false
        color: Kirigami.Theme.backgroundColor
        corners.topLeftRadius: Kirigami.Units.gridUnit
        corners.topRightRadius: Kirigami.Units.gridUnit
        corners.bottomLeftRadius: root.sheet ? 0 : Kirigami.Units.gridUnit
        corners.bottomRightRadius: root.sheet ? 0 : Kirigami.Units.gridUnit
        shadow.size: Kirigami.Units.gridUnit
        shadow.color: Qt.rgba(0, 0, 0, 0.25)
    }

    contentItem: Flickable {
        implicitHeight: column.implicitHeight
        contentHeight: column.implicitHeight
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        interactive: contentHeight > height

        ColumnLayout {
            id: column
            width: parent.width
            spacing: 0

            Rectangle {
                visible: root.sheet
                Layout.alignment: Qt.AlignHCenter
                Layout.topMargin: Kirigami.Units.smallSpacing * 2
                implicitWidth: Kirigami.Units.gridUnit * 2.5
                implicitHeight: 4
                radius: 2
                color: Kirigami.ColorUtils.linearInterpolation(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.25)
            }

            Kirigami.Heading {
                visible: root.title.length > 0
                Layout.fillWidth: true
                Layout.margins: Kirigami.Units.largeSpacing
                Layout.bottomMargin: 0
                level: 4
                text: root.title
                elide: Text.ElideRight
                maximumLineCount: 1
            }

            Item {
                id: headerSlot
                Layout.fillWidth: true
                implicitHeight: childrenRect.height
                visible: children.length > 0
            }

            Repeater {
                model: root.actions
                delegate: QQC2.ItemDelegate {
                    required property var modelData
                    Layout.fillWidth: true
                    visible: modelData.visible
                    enabled: modelData.enabled
                    implicitHeight: Style.touchTarget
                    leftPadding: Kirigami.Units.largeSpacing * 1.5
                    icon.name: modelData.icon.name
                    icon.color: modelData.icon.color
                    text: modelData.text
                    onClicked: {
                        root.close();
                        modelData.trigger();
                    }
                }
            }

            Item {
                implicitHeight: Kirigami.Units.largeSpacing
            }
        }
    }
}

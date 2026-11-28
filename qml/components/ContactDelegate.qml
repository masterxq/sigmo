// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.ui

// One person in a list: picture, name (or the subtitle if there is no name), subtitle, and optionally a check
// box (selection) or a busy indicator.
QQC2.ItemDelegate {
    id: root

    // Avatar key: "c:<aci>" for Signal contacts, "p:<number>" for phone book entries.
    property string avatarKey
    property string avatarPath
    property string name
    property string subtitle
    property bool selectable: false
    property bool selected: false
    property bool busy: false
    // Short note at the end of the row, e.g. the role in a group.
    property string trailingText

    width: ListView.view ? ListView.view.width : implicitWidth
    implicitHeight: Kirigami.Units.gridUnit * 3.4
    Accessible.name: name || subtitle
    Accessible.checkable: selectable
    Accessible.checked: selected

    contentItem: RowLayout {
        spacing: Kirigami.Units.largeSpacing
        ThreadAvatar {
            Layout.preferredWidth: Kirigami.Units.gridUnit * 2.4
            Layout.preferredHeight: Layout.preferredWidth
            key: root.avatarKey
            kind: "contact"
            path: root.avatarPath
            name: root.name
        }
        ColumnLayout {
            Layout.fillWidth: true
            spacing: 0
            QQC2.Label {
                Layout.fillWidth: true
                text: root.name || root.subtitle
                elide: Text.ElideRight
            }
            QQC2.Label {
                Layout.fillWidth: true
                visible: root.name.length > 0 && text.length > 0 && text !== root.name
                text: root.subtitle
                font.pointSize: Style.smallPt
                color: Kirigami.Theme.disabledTextColor
                elide: Text.ElideRight
            }
        }
        QQC2.Label {
            visible: text.length > 0
            text: root.trailingText
            font.pointSize: Style.smallPt
            color: Kirigami.Theme.disabledTextColor
        }
        QQC2.BusyIndicator {
            Layout.preferredWidth: Kirigami.Units.iconSizes.medium
            Layout.preferredHeight: Layout.preferredWidth
            visible: running
            running: root.busy
        }
        // Shows the state; a tap on it acts like a tap on the row. It stays checkable (Breeze hides the box of a
        // check box that is not) and keeps its state itself: the selection decides.
        QQC2.CheckBox {
            objectName: "selectionBox"
            visible: root.selectable
            checked: root.selected
            nextCheckState: () => checkState
            focusPolicy: Qt.NoFocus
            onClicked: root.clicked()
            Accessible.ignored: true
        }
    }
}

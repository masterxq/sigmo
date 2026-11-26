// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.ui
import "../js/Emoji.js" as Emoji

// Full emoji grid with category tabs and recently used emojis.
QQC2.Popup {
    id: root

    property var recent: []
    readonly property bool sheet: (parent ? parent.width : 0) < Kirigami.Units.gridUnit * 30
    property int category: recent.length > 0 ? -1 : 0

    signal picked(string emoji)

    parent: QQC2.Overlay.overlay
    modal: true
    focus: true
    padding: 0
    width: sheet ? parent.width : Math.min(parent.width - Kirigami.Units.gridUnit * 2, Kirigami.Units.gridUnit * 24)
    height: Math.min(parent.height * (sheet ? 0.6 : 0.8), Kirigami.Units.gridUnit * 22)
    x: sheet ? 0 : Math.round((parent.width - width) / 2)
    y: sheet ? parent.height - height : Math.round((parent.height - height) / 2)

    QQC2.Overlay.modal: Rectangle {
        color: Qt.rgba(0, 0, 0, 0.4)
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

    contentItem: ColumnLayout {
        spacing: 0

        // category bar
        QQC2.ScrollView {
            Layout.fillWidth: true
            Layout.topMargin: Kirigami.Units.smallSpacing
            QQC2.ScrollBar.horizontal.policy: QQC2.ScrollBar.AlwaysOff
            contentHeight: tabs.implicitHeight
            RowLayout {
                id: tabs
                spacing: 0
                Repeater {
                    model: (root.recent.length > 0 ? [{ icon: "🕘", index: -1 }] : []).concat(Emoji.categories.map((c, i) => ({ icon: c.icon, index: i })))
                    delegate: QQC2.ToolButton {
                        required property var modelData
                        implicitWidth: Style.touchTarget
                        implicitHeight: Style.touchTarget
                        checked: root.category === modelData.index
                        text: modelData.icon
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.3
                        onClicked: root.category = modelData.index
                    }
                }
            }
        }

        Kirigami.Separator {
            Layout.fillWidth: true
        }

        GridView {
            id: grid
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            readonly property int columns: Math.max(6, Math.floor(width / (Kirigami.Units.gridUnit * 2.6)))
            cellWidth: Math.floor(width / columns)
            cellHeight: cellWidth
            model: root.category < 0 ? root.recent : Emoji.list(root.category)
            QQC2.ScrollBar.vertical: QQC2.ScrollBar {}
            delegate: QQC2.ItemDelegate {
                required property string modelData
                width: grid.cellWidth
                height: grid.cellHeight
                contentItem: QQC2.Label {
                    text: parent.modelData
                    horizontalAlignment: Text.AlignHCenter
                    verticalAlignment: Text.AlignVCenter
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.7
                }
                onClicked: {
                    root.picked(modelData);
                    root.close();
                }
            }
        }
    }
}

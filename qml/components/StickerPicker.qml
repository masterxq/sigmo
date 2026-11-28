// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// The installed sticker packs: one tab per pack, its stickers in a grid. The packs come from the core each time
// the picker opens (the phone may have installed one meanwhile).
QQC2.Popup {
    id: root

    // [{id, title, author, cover, stickers: [{id, emoji, file}]}]
    property var packs: []
    property int current: 0
    property bool loaded: false
    readonly property bool sheet: (parent ? parent.width : 0) < Kirigami.Units.gridUnit * 30
    readonly property var pack: packs.length > 0 ? packs[Math.min(current, packs.length - 1)] : null

    signal picked(string packId, int stickerId)

    parent: QQC2.Overlay.overlay
    modal: true
    focus: true
    padding: 0
    width: sheet ? parent.width : Math.min(parent.width - Kirigami.Units.gridUnit * 2, Kirigami.Units.gridUnit * 24)
    height: Math.min(parent.height * (sheet ? 0.6 : 0.8), Kirigami.Units.gridUnit * 22)
    x: sheet ? 0 : Math.round((parent.width - width) / 2)
    y: sheet ? parent.height - height : Math.round((parent.height - height) / 2)

    onAboutToShow: {
        loaded = false;
        load.run(Sigmo.requestStickerPacks());
    }

    PendingCommand {
        id: load
        onSucceeded: data => {
            root.packs = data.packs || [];
            root.current = Math.min(root.current, Math.max(0, root.packs.length - 1));
            root.loaded = true;
        }
        onFailed: root.loaded = true
    }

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

        // one tab per pack
        QQC2.ScrollView {
            visible: root.packs.length > 0
            Layout.fillWidth: true
            Layout.topMargin: Kirigami.Units.smallSpacing
            QQC2.ScrollBar.horizontal.policy: QQC2.ScrollBar.AlwaysOff
            contentHeight: tabs.implicitHeight
            RowLayout {
                id: tabs
                spacing: 0
                Repeater {
                    model: root.packs
                    delegate: QQC2.ToolButton {
                        required property var modelData
                        required property int index
                        implicitWidth: Style.touchTarget
                        implicitHeight: Style.touchTarget
                        checked: root.current === index
                        text: modelData.title
                        display: QQC2.AbstractButton.IconOnly
                        QQC2.ToolTip.text: modelData.title
                        QQC2.ToolTip.visible: hovered
                        onClicked: root.current = index
                        contentItem: Image {
                            source: Sigmo.fileUrl(parent.modelData.cover || "")
                            fillMode: Image.PreserveAspectFit
                            sourceSize.width: Kirigami.Units.iconSizes.medium * 2
                            sourceSize.height: Kirigami.Units.iconSizes.medium * 2
                            asynchronous: true
                        }
                    }
                }
            }
        }

        Kirigami.Separator {
            visible: root.packs.length > 0
            Layout.fillWidth: true
        }

        QQC2.Label {
            visible: root.pack !== null
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.smallSpacing
            text: root.pack ? (root.pack.author ? i18nc("sticker pack %1 by %2", "%1 · %2", root.pack.title, root.pack.author) : root.pack.title) : ""
            elide: Text.ElideRight
            font.pointSize: Style.smallPt
            color: Kirigami.Theme.disabledTextColor
        }

        GridView {
            id: grid
            visible: root.pack !== null
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            readonly property int columns: Math.max(3, Math.floor(width / (Kirigami.Units.gridUnit * 5)))
            cellWidth: Math.floor(width / columns)
            cellHeight: cellWidth
            model: root.pack ? root.pack.stickers : []
            QQC2.ScrollBar.vertical: QQC2.ScrollBar {}
            delegate: QQC2.ItemDelegate {
                id: cell
                required property var modelData
                width: grid.cellWidth
                height: grid.cellHeight
                Accessible.name: modelData.emoji || i18nc("@action:button", "Sticker")
                contentItem: Image {
                    source: Sigmo.fileUrl(cell.modelData.file)
                    fillMode: Image.PreserveAspectFit
                    asynchronous: true
                    sourceSize.width: grid.cellWidth * 2
                    sourceSize.height: grid.cellHeight * 2
                }
                onClicked: {
                    root.picked(root.pack.id, modelData.id);
                    root.close();
                }
            }
        }

        Kirigami.PlaceholderMessage {
            visible: root.loaded && root.packs.length === 0
            Layout.fillWidth: true
            Layout.fillHeight: true
            Layout.margins: Kirigami.Units.largeSpacing
            icon.name: "face-smile"
            text: i18n("No sticker packs")
            explanation: i18n("Sticker packs you install on your phone appear here. You can also add the pack of a sticker you received: press and hold the sticker.")
        }
        QQC2.BusyIndicator {
            visible: !root.loaded
            running: visible
            Layout.alignment: Qt.AlignCenter
            Layout.fillHeight: true
        }
    }
}

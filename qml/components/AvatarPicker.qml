// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Dialogs
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// Large round picture. A tap shows the picture full size; when editable (camera badge) it also offers to choose a
// new picture or to remove the current one, and the page applies the result (chosen(localPath) / removed()).
QQC2.AbstractButton {
    id: root

    property alias key: avatar.key
    property alias path: avatar.path
    property alias name: avatar.name
    property bool editable: true
    property string dialogTitle: i18nc("@title:window", "Choose picture")

    signal chosen(string localPath)
    signal removed()

    implicitWidth: Kirigami.Units.gridUnit * 6
    implicitHeight: implicitWidth
    readonly property bool hasPicture: avatar.path.length > 0
    enabled: editable || hasPicture
    Accessible.name: editable ? i18nc("@action:button", "Change picture") : i18nc("@action:button", "Show picture")
    onClicked: {
        if (!editable)
            showPicture();
        else if (hasPicture)
            menu.open();
        else
            fileDialog.open();
    }

    function showPicture() {
        applicationWindow().openLayer("pages/ImageViewerPage.qml", avatar.name ? { source: avatar.path, title: avatar.name } : { source: avatar.path });
    }

    contentItem: ThreadAvatar {
        id: avatar
    }

    Rectangle {
        visible: root.editable
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        width: Math.round(root.width / 3)
        height: width
        radius: width / 2
        color: root.pressed ? Style.accentPressed : Style.accent
        border.width: 3
        border.color: Kirigami.Theme.backgroundColor
        Kirigami.Icon {
            anchors.centerIn: parent
            width: Kirigami.Units.iconSizes.small
            height: width
            source: "camera-photo"
            color: Style.textOnAccent
            isMask: true
        }
    }

    FileDialog {
        id: fileDialog
        title: root.dialogTitle
        nameFilters: [i18n("Images (*.png *.jpg *.jpeg *.webp)")]
        onAccepted: root.chosen(Sigmo.localPath(selectedFile))
    }

    ActionSheet {
        id: menu
        actions: [
            Kirigami.Action {
                icon.name: "view-preview"
                text: i18nc("@action", "Show picture")
                onTriggered: root.showPicture()
            },
            Kirigami.Action {
                icon.name: "document-open"
                text: i18nc("@action", "Change picture…")
                onTriggered: fileDialog.open()
            },
            Kirigami.Action {
                icon.name: "edit-delete"
                text: i18nc("@action", "Remove picture")
                onTriggered: root.removed()
            }
        ]
    }
}

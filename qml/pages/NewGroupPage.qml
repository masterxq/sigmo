// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import QtQuick.Dialogs
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// Create a group (members, then name and picture), or add members to an existing group (addToGroup set).
Kirigami.ScrollablePage {
    id: page

    property string addToGroup
    property var existing: []
    // members | details
    property string step: "members"
    property string avatarPath
    property double pendingCreate: -1

    title: addToGroup ? i18nc("@title", "Add members") : step === "members" ? i18nc("@title", "New group") : i18nc("@title", "Name the group")

    Connections {
        target: Sigmo
        function onCommandFinished(id, ok, error, data) {
            if (id !== page.pendingCreate)
                return;
            page.pendingCreate = -1;
            if (ok && data.thread)
                applicationWindow().openThread(data.thread);
            else
                applicationWindow().showPassiveNotification(i18n("The group could not be created: %1", error));
        }
    }

    actions: [
        Kirigami.Action {
            visible: page.step === "members"
            icon.name: page.addToGroup ? "list-add-user" : "go-next"
            text: page.addToGroup ? i18nc("@action:button", "Add (%1)", contacts.selected.length) : i18nc("@action:button", "Next")
            enabled: contacts.selected.length > 0 || !page.addToGroup
            onTriggered: {
                if (page.addToGroup) {
                    Sigmo.addGroupMembers(page.addToGroup, contacts.selected);
                    applicationWindow().pageStack.layers.pop();
                } else {
                    page.step = "details";
                }
            }
        },
        Kirigami.Action {
            visible: page.step === "details"
            icon.name: "dialog-ok-apply"
            text: i18nc("@action:button", "Create")
            enabled: nameField.text.trim().length > 0 && page.pendingCreate < 0
            onTriggered: page.pendingCreate = Sigmo.createGroup(nameField.text.trim(), contacts.selected, page.avatarPath)
        }
    ]

    FileDialog {
        id: pictureDialog
        title: i18nc("@title:window", "Choose group picture")
        nameFilters: [i18n("Images (*.png *.jpg *.jpeg *.webp)")]
        onAccepted: page.avatarPath = Sigmo.localPath(selectedFile)
    }

    header: QQC2.Control {
        visible: page.step === "members"
        padding: Kirigami.Units.largeSpacing
        contentItem: ColumnLayout {
            Kirigami.SearchField {
                id: searchField
                Layout.fillWidth: true
                placeholderText: i18nc("@info:placeholder", "Search contacts")
            }
            Flow {
                Layout.fillWidth: true
                visible: contacts.selected.length > 0
                spacing: Kirigami.Units.smallSpacing
                Repeater {
                    model: contacts.selected
                    delegate: Kirigami.Chip {
                        required property string modelData
                        text: Sigmo.displayName(modelData)
                        checkable: false
                        closable: true
                        onRemoved: contacts.toggleSelected(modelData)
                    }
                }
            }
        }
    }

    // ---- step 1: members
    ListView {
        id: list
        visible: page.step === "members"
        model: ContactModel {
            id: contacts
            filterText: searchField.text
            excluded: page.existing
        }
        delegate: QQC2.CheckDelegate {
            id: row
            required property string aci
            required property string name
            required property string avatar
            required property string subtitle
            required property bool selected
            width: ListView.view.width
            implicitHeight: Kirigami.Units.gridUnit * 3.4
            checked: selected
            onToggled: contacts.toggleSelected(aci)
            contentItem: RowLayout {
                spacing: Kirigami.Units.largeSpacing
                ThreadAvatar {
                    Layout.preferredWidth: Kirigami.Units.gridUnit * 2.4
                    Layout.preferredHeight: Layout.preferredWidth
                    key: "c:" + row.aci
                    path: row.avatar
                    name: row.name
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    Layout.rightMargin: row.indicator.width + Kirigami.Units.largeSpacing
                    spacing: 0
                    QQC2.Label {
                        Layout.fillWidth: true
                        text: row.name || row.subtitle
                        elide: Text.ElideRight
                    }
                    QQC2.Label {
                        Layout.fillWidth: true
                        visible: row.name.length > 0
                        text: row.subtitle
                        font.pointSize: Style.smallPt
                        color: Kirigami.Theme.disabledTextColor
                        elide: Text.ElideRight
                    }
                }
            }
        }
        Kirigami.PlaceholderMessage {
            anchors.centerIn: parent
            width: parent.width - Kirigami.Units.gridUnit * 4
            visible: list.count === 0
            text: i18n("No contacts")
        }
    }

    // ---- step 2: name and picture
    ColumnLayout {
        visible: page.step === "details"
        spacing: Kirigami.Units.largeSpacing

        QQC2.AbstractButton {
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: Kirigami.Units.gridUnit
            implicitWidth: Kirigami.Units.gridUnit * 6
            implicitHeight: implicitWidth
            onClicked: pictureDialog.open()
            Accessible.name: i18nc("@action:button", "Choose group picture")
            contentItem: ThreadAvatar {
                key: "g:new"
                path: page.avatarPath
                name: nameField.text
            }
            Rectangle {
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                width: Kirigami.Units.gridUnit * 2
                height: width
                radius: width / 2
                color: Style.accent
                border.width: 3
                border.color: Kirigami.Theme.backgroundColor
                Kirigami.Icon {
                    anchors.centerIn: parent
                    width: Kirigami.Units.iconSizes.small
                    height: width
                    source: "camera-photo"
                    color: "white"
                    isMask: true
                }
            }
        }
        QQC2.TextField {
            id: nameField
            Layout.fillWidth: true
            Layout.maximumWidth: Kirigami.Units.gridUnit * 24
            Layout.alignment: Qt.AlignHCenter
            implicitHeight: Style.touchTarget
            placeholderText: i18nc("@info:placeholder", "Group name (required)")
            maximumLength: 32
            onVisibleChanged: if (visible) forceActiveFocus()
        }
        QQC2.Label {
            Layout.fillWidth: true
            Layout.maximumWidth: Kirigami.Units.gridUnit * 24
            Layout.alignment: Qt.AlignHCenter
            wrapMode: Text.Wrap
            color: Kirigami.Theme.disabledTextColor
            text: contacts.selected.length > 0 ? i18np("With %2", "With %1 members: %2", contacts.selected.length,
                                                       contacts.selected.map(a => Sigmo.displayName(a)).join(", "))
                                               : i18n("No members yet. You can add people later.")
        }
        QQC2.Button {
            Layout.alignment: Qt.AlignHCenter
            text: i18nc("@action:button", "Back to members")
            flat: true
            onClicked: page.step = "members"
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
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

    title: addToGroup ? i18nc("@title", "Add members") : step === "members" ? i18nc("@title", "New group") : i18nc("@title", "Name the group")

    // Preview tool: a person picked as member.
    function previewSelect(aci) {
        contacts.toggleSelected(aci);
    }

    PendingCommand {
        id: command
        onSucceeded: data => {
            if (page.addToGroup) {
                if ((data.invited || []).length > 0)
                    applicationWindow().showPassiveNotification(i18np("%1 person was invited and joins after accepting.",
                                                                      "%1 people were invited and join after accepting.",
                                                                      data.invited.length));
                applicationWindow().pageStack.layers.pop();
            } else if (data.thread) {
                applicationWindow().openThread(data.thread);
            }
        }
    }

    actions: [
        Kirigami.Action {
            visible: page.step === "members"
            icon.name: page.addToGroup ? "list-add-user" : "go-next"
            text: page.addToGroup ? i18nc("@action:button", "Add (%1)", contacts.selected.length) : i18nc("@action:button", "Next")
            enabled: (contacts.selected.length > 0 || !page.addToGroup) && !command.busy
            onTriggered: {
                if (page.addToGroup)
                    command.run(Sigmo.addGroupMembers(page.addToGroup, contacts.selected));
                else
                    page.step = "details";
            }
        },
        Kirigami.Action {
            visible: page.step === "details"
            icon.name: "dialog-ok-apply"
            text: i18nc("@action:button", "Create")
            enabled: nameField.text.trim().length > 0 && !command.busy
            onTriggered: command.run(Sigmo.createGroup(nameField.text.trim(), contacts.selected, page.avatarPath))
        }
    ]

    header: QQC2.Control {
        objectName: "groupHeader"
        visible: page.step === "members"
        padding: Kirigami.Units.largeSpacing
        contentItem: ColumnLayout {
            Kirigami.SearchField {
                id: searchField
                objectName: "groupSearchField"
                Layout.fillWidth: true
                placeholderText: i18nc("@info:placeholder", "Search contacts")
            }
            // The people picked so far: one row of fixed height that scrolls sideways, newest at the end. It
            // appears with the first pick and never grows, so the list below only moves once, by a known height.
            ListView {
                id: chips
                objectName: "groupChips"
                Layout.fillWidth: true
                Layout.preferredHeight: Style.touchTarget
                visible: count > 0
                orientation: ListView.Horizontal
                spacing: Kirigami.Units.smallSpacing
                clip: true
                model: contacts.selected
                onCountChanged: positionViewAtEnd()
                delegate: Kirigami.Chip {
                    required property string modelData
                    anchors.verticalCenter: parent ? parent.verticalCenter : undefined
                    text: Sigmo.displayName(modelData)
                    checkable: false
                    closable: true
                    focusPolicy: Qt.NoFocus
                    onRemoved: contacts.toggleSelected(modelData)
                }
            }
        }
    }

    footer: BusyBar {
        running: command.busy
    }

    // ---- step 1: members
    ListView {
        id: list
        objectName: "groupContactList"
        visible: page.step === "members"
        // No current row until the keyboard moves there: its highlight looks like a picked person.
        currentIndex: -1
        model: ContactModel {
            id: contacts
            filterText: searchField.text
            excluded: page.existing
            // A list at its start stays there when the row of picked people appears or goes (the header changes
            // height); otherwise its first contact would end up half hidden under the header.
            onSelectedChanged: {
                if (list.atYBeginning)
                    Qt.callLater(list.positionViewAtBeginning);
            }
        }
        delegate: ContactDelegate {
            required property string aci
            required property string avatar
            required name
            required subtitle
            required selected
            avatarKey: "c:" + aci
            avatarPath: avatar
            selectable: true
            onClicked: contacts.toggleSelected(aci)
        }
        ContactsPlaceholder {
            anchors.centerIn: parent
            width: parent.width - Kirigami.Units.gridUnit * 4
            visible: list.count === 0
            searching: searchField.text.length > 0
            hiddenCount: contacts.hiddenCount
        }
    }

    // ---- step 2: name and picture
    ColumnLayout {
        visible: page.step === "details"
        spacing: Kirigami.Units.largeSpacing

        AvatarPicker {
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: Kirigami.Units.gridUnit
            key: "g:new"
            path: page.avatarPath
            name: nameField.text
            dialogTitle: i18nc("@title:window", "Choose group picture")
            onChosen: localPath => page.avatarPath = localPath
            onRemoved: page.avatarPath = ""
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
            onAccepted: if (text.trim().length > 0 && !command.busy) command.run(Sigmo.createGroup(text.trim(), contacts.selected, page.avatarPath))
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
            enabled: !command.busy
            onClicked: page.step = "members"
        }
    }
}

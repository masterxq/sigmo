// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import QtQuick.Dialogs
import org.kde.kirigami as Kirigami
import org.kde.kirigamiaddons.formcard as FormCard
import org.sigmo.models
import org.sigmo.ui

// Details of a chat: picture, name, description, members, invite link, mute, block, leave, delete history.
FormCard.FormCardPage {
    id: page

    property string threadId
    property var thread: Sigmo.thread(threadId)
    readonly property bool isGroup: threadId.startsWith("g:")
    readonly property bool isSelf: thread.kind === "self"
    readonly property string aci: Sigmo.aciOfThread(threadId)
    readonly property var contact: Sigmo.contact(aci)
    readonly property bool admin: isGroup && members.iAmAdmin && !thread.left
    readonly property bool muted: (thread.muted_until || 0) < 0 || (thread.muted_until || 0) > Sigmo.now()
    // Disappearing messages timer in seconds (0 = off).
    property int expireTimer: Sigmo.expireTimer(threadId)
    property double pendingExpiry: -1

    title: isGroup ? i18nc("@title", "Group details") : i18nc("@title", "Chat details")

    GroupMemberModel {
        id: members
        group: page.isGroup ? page.threadId : ""
    }

    Connections {
        target: Sigmo
        function onCoreEvent(type, payload) {
            if (type === "thread_updated" || type === "group_updated") {
                page.thread = Sigmo.thread(page.threadId);
                page.expireTimer = Sigmo.expireTimer(page.threadId);
            }
        }
        function onCommandFinished(id, ok, error, data) {
            if (id !== page.pendingExpiry)
                return;
            page.pendingExpiry = -1;
            if (ok)
                page.expireTimer = data.seconds !== undefined ? data.seconds : Sigmo.expireTimer(page.threadId);
            else if (error.startsWith("unknown_command"))
                applicationWindow().showPassiveNotification(i18n("Changing disappearing messages is not supported yet."));
            else
                applicationWindow().showPassiveNotification(i18n("Could not change disappearing messages: %1", error));
        }
    }

    function callHint() {
        applicationWindow().showPassiveNotification(i18n("Calls are not available yet. They will come in a later version."));
    }

    FileDialog {
        id: pictureDialog
        title: i18nc("@title:window", "Choose group picture")
        nameFilters: [i18n("Images (*.png *.jpg *.jpeg *.webp)")]
        onAccepted: Sigmo.updateGroup(page.threadId, { avatar: Sigmo.localPath(selectedFile) })
    }

    // ---- header: picture, name, description, quick actions
    ColumnLayout {
        Layout.fillWidth: true
        Layout.topMargin: Kirigami.Units.gridUnit
        spacing: Kirigami.Units.smallSpacing

        Item {
            Layout.alignment: Qt.AlignHCenter
            implicitWidth: Kirigami.Units.gridUnit * 6
            implicitHeight: implicitWidth
            ThreadAvatar {
                anchors.fill: parent
                key: page.threadId
                path: page.thread.avatar || ""
                name: page.isSelf ? i18n("Note to Self") : (page.thread.title || "")
            }
            QQC2.RoundButton {
                implicitWidth: Style.touchTarget
                implicitHeight: Style.touchTarget
                visible: page.admin
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                icon.name: "camera-photo"
                text: i18nc("@action:button", "Change picture")
                display: QQC2.AbstractButton.IconOnly
                onClicked: pictureMenu.open()
            }
        }
        Kirigami.Heading {
            Layout.fillWidth: true
            Layout.topMargin: Kirigami.Units.largeSpacing
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.Wrap
            level: 2
            text: page.isSelf ? i18n("Note to Self") : (page.thread.title || "")
        }
        QQC2.Label {
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.gridUnit
            Layout.rightMargin: Kirigami.Units.gridUnit
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.Wrap
            visible: text.length > 0
            color: Kirigami.Theme.disabledTextColor
            text: page.isGroup ? (members.description || i18np("Group with %1 member", "Group with %1 members", members.memberCount))
                               : [page.contact.number ? Sigmo.formatPhone(page.contact.number) : "",
                                  page.contact.username ? "@" + page.contact.username : ""].filter(s => s).join("  ·  ")
        }

        RowLayout {
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: Kirigami.Units.largeSpacing
            spacing: Kirigami.Units.largeSpacing
            visible: !page.isSelf
            Repeater {
                model: [
                    { icon: "call-start", text: i18nc("@action:button", "Call"), act: "call" },
                    { icon: "camera-video-symbolic", text: i18nc("@action:button", "Video"), act: "call" },
                    { icon: page.muted ? "notifications" : "notifications-disabled",
                      text: page.muted ? i18nc("@action:button", "Unmute") : i18nc("@action:button", "Mute"), act: "mute" }
                ]
                delegate: QQC2.AbstractButton {
                    id: quickButton
                    required property var modelData
                    implicitWidth: Kirigami.Units.gridUnit * 4.5
                    implicitHeight: Kirigami.Units.gridUnit * 3.6
                    opacity: modelData.act === "call" ? 0.55 : 1
                    onClicked: modelData.act === "call" ? page.callHint() : muteMenu.open()
                    background: Rectangle {
                        radius: Kirigami.Units.largeSpacing
                        color: quickButton.pressed ? Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.12)
                                                   : Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.06)
                    }
                    contentItem: ColumnLayout {
                        spacing: Kirigami.Units.smallSpacing
                        Kirigami.Icon {
                            Layout.alignment: Qt.AlignHCenter
                            source: quickButton.modelData.icon
                            implicitWidth: Kirigami.Units.iconSizes.smallMedium
                            implicitHeight: implicitWidth
                        }
                        QQC2.Label {
                            Layout.alignment: Qt.AlignHCenter
                            text: quickButton.modelData.text
                            font.pointSize: Style.smallPt
                        }
                    }
                }
            }
        }
        QQC2.Label {
            Layout.alignment: Qt.AlignHCenter
            visible: !page.isSelf
            text: i18n("Calls are coming later")
            font.pointSize: Style.smallPt
            color: Kirigami.Theme.disabledTextColor
        }
    }

    // ---- group: edit
    FormCard.FormHeader {
        visible: page.admin
        title: i18nc("@title:group", "Group")
    }
    FormCard.FormCard {
        visible: page.admin
        FormCard.FormButtonDelegate {
            icon.name: "document-edit"
            text: i18nc("@action", "Edit name and description")
            onClicked: editDialog.open()
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormButtonDelegate {
            icon.name: "insert-link"
            text: i18nc("@action", "Invite link")
            description: members.inviteLink.length > 0 ? i18n("Tap to copy. Anyone with the link can ask to join.") : i18n("No invite link")
            enabled: members.inviteLink.length > 0
            onClicked: {
                Sigmo.copyToClipboard(members.inviteLink);
                applicationWindow().showPassiveNotification(i18n("Invite link copied"));
            }
        }
    }

    // ---- group: members
    FormCard.FormHeader {
        visible: page.isGroup
        title: i18ncp("@title:group", "%1 member", "%1 members", members.memberCount)
    }
    FormCard.FormCard {
        visible: page.isGroup
        FormCard.FormButtonDelegate {
            visible: page.admin
            icon.name: "list-add-user"
            text: i18nc("@action", "Add members")
            onClicked: applicationWindow().openLayer("pages/NewGroupPage.qml", { addToGroup: page.threadId, existing: members.memberAcis })
        }
        Repeater {
            model: members
            delegate: FormCard.AbstractFormDelegate {
                id: memberRow
                required property string aci
                required property string name
                required property bool isAdmin
                required property bool pending
                required property string avatar
                required property bool isSelf
                required property string subtitle
                Layout.fillWidth: true
                onClicked: if (!isSelf) {
                    memberSheet.member = { aci: aci, name: name, pending: pending };
                    memberSheet.open();
                }
                contentItem: RowLayout {
                    spacing: Kirigami.Units.largeSpacing
                    ThreadAvatar {
                        Layout.preferredWidth: Kirigami.Units.gridUnit * 2
                        Layout.preferredHeight: Layout.preferredWidth
                        key: "c:" + memberRow.aci
                        path: memberRow.avatar
                        name: memberRow.name
                        opacity: memberRow.pending ? 0.5 : 1
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 0
                        QQC2.Label {
                            Layout.fillWidth: true
                            text: memberRow.name
                            elide: Text.ElideRight
                        }
                        QQC2.Label {
                            Layout.fillWidth: true
                            visible: text.length > 0
                            text: memberRow.subtitle
                            font.pointSize: Style.smallPt
                            color: Kirigami.Theme.disabledTextColor
                            elide: Text.ElideRight
                        }
                    }
                    QQC2.Label {
                        visible: memberRow.isAdmin
                        text: i18nc("group role", "Admin")
                        font.pointSize: Style.smallPt
                        color: Kirigami.Theme.disabledTextColor
                    }
                }
            }
        }
    }

    // ---- contact
    FormCard.FormHeader {
        visible: !page.isGroup && !page.isSelf
        title: i18nc("@title:group", "Security")
    }
    FormCard.FormCard {
        visible: !page.isGroup && !page.isSelf
        FormCard.FormButtonDelegate {
            icon.name: "security-high"
            text: i18nc("@action", "View safety number")
            onClicked: applicationWindow().openLayer("pages/SafetyNumberPage.qml", { aci: page.aci, name: page.thread.title })
        }
    }

    // ---- disappearing messages
    FormCard.FormHeader {
        visible: !page.isSelf
        title: i18nc("@title:group", "Disappearing messages")
    }
    FormCard.FormCard {
        visible: !page.isSelf
        FormCard.FormButtonDelegate {
            icon.name: "chronometer"
            enabled: page.pendingExpiry < 0 && !page.thread.left && !page.thread.blocked
            text: i18nc("@action", "Timer")
            description: page.expireTimer > 0 ? i18n("New messages disappear %1 after they were seen.", Sigmo.formatExpiry(page.expireTimer))
                                              : i18nc("disappearing messages", "Off")
            onClicked: expiryMenu.open()
        }
    }

    // ---- danger zone
    FormCard.FormHeader {
        title: i18nc("@title:group", "Chat")
    }
    FormCard.FormCard {
        FormCard.FormButtonDelegate {
            icon.name: page.thread.archived ? "archive-extract" : "archive-insert"
            text: page.thread.archived ? i18nc("@action", "Unarchive chat") : i18nc("@action", "Archive chat")
            onClicked: Sigmo.archiveThread(page.threadId, !page.thread.archived)
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormButtonDelegate {
            visible: !page.isSelf
            icon.name: "im-ban-user"
            icon.color: Kirigami.Theme.negativeTextColor
            text: page.thread.blocked ? i18nc("@action", "Unblock") : page.isGroup ? i18nc("@action", "Block group") : i18nc("@action", "Block contact")
            onClicked: page.thread.blocked ? Sigmo.setBlocked(page.threadId, false) : blockDialog.open()
        }
        FormCard.FormButtonDelegate {
            visible: page.isGroup && !page.thread.left
            icon.name: "system-log-out"
            icon.color: Kirigami.Theme.negativeTextColor
            text: i18nc("@action", "Leave group")
            onClicked: leaveDialog.open()
        }
        FormCard.FormButtonDelegate {
            icon.name: "edit-delete"
            icon.color: Kirigami.Theme.negativeTextColor
            text: i18nc("@action", "Delete chat history")
            onClicked: deleteDialog.open()
        }
    }

    Item { implicitHeight: Kirigami.Units.gridUnit }

    // ---- sheets and dialogs
    ActionSheet {
        id: pictureMenu
        actions: [
            Kirigami.Action {
                icon.name: "document-open"
                text: i18nc("@action", "Choose picture…")
                onTriggered: pictureDialog.open()
            },
            Kirigami.Action {
                icon.name: "edit-delete"
                text: i18nc("@action", "Remove picture")
                visible: (page.thread.avatar || "").length > 0
                onTriggered: Sigmo.updateGroup(page.threadId, { avatar: "" })
            }
        ]
    }

    ActionSheet {
        id: muteMenu
        title: i18nc("@title", "Mute notifications")
        actions: [
            Kirigami.Action { text: i18nc("@action", "Unmute"); visible: page.muted; icon.name: "notifications"; onTriggered: Sigmo.muteThread(page.threadId, 0) },
            Kirigami.Action { text: i18nc("@action", "For 1 hour"); onTriggered: Sigmo.muteThread(page.threadId, Sigmo.now() + 3600000) },
            Kirigami.Action { text: i18nc("@action", "For 8 hours"); onTriggered: Sigmo.muteThread(page.threadId, Sigmo.now() + 8 * 3600000) },
            Kirigami.Action { text: i18nc("@action", "For 1 day"); onTriggered: Sigmo.muteThread(page.threadId, Sigmo.now() + 24 * 3600000) },
            Kirigami.Action { text: i18nc("@action", "For 1 week"); onTriggered: Sigmo.muteThread(page.threadId, Sigmo.now() + 7 * 24 * 3600000) },
            Kirigami.Action { text: i18nc("@action", "Always"); onTriggered: Sigmo.muteThread(page.threadId, -1) }
        ]
    }

    ActionSheet {
        id: expiryMenu
        title: i18nc("@title", "Disappearing messages")
        function choose(seconds) {
            if (seconds !== page.expireTimer)
                page.pendingExpiry = Sigmo.setExpiry(page.threadId, seconds);
        }
        actions: [
            Kirigami.Action { text: Sigmo.formatExpiry(0); icon.name: page.expireTimer === 0 ? "checkmark" : ""; onTriggered: expiryMenu.choose(0) },
            Kirigami.Action { text: Sigmo.formatExpiry(30); icon.name: page.expireTimer === 30 ? "checkmark" : ""; onTriggered: expiryMenu.choose(30) },
            Kirigami.Action { text: Sigmo.formatExpiry(300); icon.name: page.expireTimer === 300 ? "checkmark" : ""; onTriggered: expiryMenu.choose(300) },
            Kirigami.Action { text: Sigmo.formatExpiry(3600); icon.name: page.expireTimer === 3600 ? "checkmark" : ""; onTriggered: expiryMenu.choose(3600) },
            Kirigami.Action { text: Sigmo.formatExpiry(28800); icon.name: page.expireTimer === 28800 ? "checkmark" : ""; onTriggered: expiryMenu.choose(28800) },
            Kirigami.Action { text: Sigmo.formatExpiry(86400); icon.name: page.expireTimer === 86400 ? "checkmark" : ""; onTriggered: expiryMenu.choose(86400) },
            Kirigami.Action { text: Sigmo.formatExpiry(604800); icon.name: page.expireTimer === 604800 ? "checkmark" : ""; onTriggered: expiryMenu.choose(604800) },
            Kirigami.Action { text: Sigmo.formatExpiry(2419200); icon.name: page.expireTimer === 2419200 ? "checkmark" : ""; onTriggered: expiryMenu.choose(2419200) }
        ]
    }

    ActionSheet {
        id: memberSheet
        property var member: ({})
        title: member.name || ""
        actions: [
            Kirigami.Action {
                icon.name: "dialog-messages"
                text: i18nc("@action", "Send message")
                visible: !memberSheet.member.pending
                onTriggered: applicationWindow().openThread(Sigmo.threadForContact(memberSheet.member.aci))
            },
            Kirigami.Action {
                icon.name: "list-remove-user"
                icon.color: Kirigami.Theme.negativeTextColor
                text: memberSheet.member.pending ? i18nc("@action", "Revoke invitation") : i18nc("@action", "Remove from group")
                visible: page.admin
                onTriggered: Sigmo.removeGroupMember(page.threadId, memberSheet.member.aci)
            }
        ]
    }

    Kirigami.Dialog {
        id: editDialog
        title: i18nc("@title:dialog", "Edit group")
        standardButtons: Kirigami.Dialog.Save | Kirigami.Dialog.Cancel
        preferredWidth: Kirigami.Units.gridUnit * 22
        padding: Kirigami.Units.largeSpacing
        onOpened: {
            titleField.text = members.title;
            descriptionField.text = members.description;
            titleField.forceActiveFocus();
        }
        onAccepted: {
            let changes = {};
            if (titleField.text.trim() !== members.title && titleField.text.trim().length > 0)
                changes.title = titleField.text.trim();
            if (descriptionField.text.trim() !== members.description)
                changes.description = descriptionField.text.trim();
            if (Object.keys(changes).length > 0)
                Sigmo.updateGroup(page.threadId, changes);
        }
        ColumnLayout {
            spacing: Kirigami.Units.largeSpacing
            QQC2.TextField {
                id: titleField
                Layout.fillWidth: true
                placeholderText: i18nc("@info:placeholder", "Group name")
                maximumLength: 32
            }
            QQC2.TextArea {
                id: descriptionField
                Layout.fillWidth: true
                Layout.preferredHeight: Kirigami.Units.gridUnit * 5
                placeholderText: i18nc("@info:placeholder", "Description (optional)")
                wrapMode: TextEdit.Wrap
            }
        }
    }

    Kirigami.PromptDialog {
        id: leaveDialog
        title: i18nc("@title:dialog", "Leave group?")
        subtitle: i18n("You will no longer receive messages from this group.")
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Leave")
                icon.name: "system-log-out"
                onTriggered: {
                    Sigmo.leaveGroup(page.threadId);
                    leaveDialog.close();
                }
            }
        ]
    }

    Kirigami.PromptDialog {
        id: blockDialog
        title: page.isGroup ? i18nc("@title:dialog", "Block group?") : i18nc("@title:dialog", "Block %1?", page.thread.title || "")
        subtitle: page.isGroup ? i18n("You will leave the group and no longer receive its messages or invitations.")
                               : i18n("Blocked people cannot call you or send you messages.")
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Block")
                icon.name: "im-ban-user"
                onTriggered: {
                    Sigmo.setBlocked(page.threadId, true);
                    blockDialog.close();
                }
            }
        ]
    }

    Kirigami.PromptDialog {
        id: deleteDialog
        title: i18nc("@title:dialog", "Delete chat history?")
        subtitle: i18n("All messages of this chat will be deleted from this device.")
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Delete")
                icon.name: "edit-delete"
                onTriggered: {
                    deleteDialog.close();
                    applicationWindow().closeThread();
                    Sigmo.deleteThread(page.threadId);
                }
            }
        ]
    }
}

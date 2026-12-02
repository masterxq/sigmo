// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.kirigamiaddons.formcard as FormCard
import org.sigmo.models
import org.sigmo.ui

// Details of a chat: picture, name, description, notifications, members, invite link, disappearing messages,
// archive, block, leave, delete history. For a person ("c:<aci>") this is also the view of them when there is no
// chat yet; groupId adds their role in that group and, for its admins, removing them.
FormCard.FormCardPage {
    id: page

    property string threadId
    // Group the person was reached from (member list, author in a group chat); "" otherwise.
    property string groupId
    property var thread: Sigmo.thread(threadId)
    readonly property bool hasThread: thread.id !== undefined
    readonly property bool isGroup: threadId.startsWith("g:")
    readonly property bool isSelf: threadId.startsWith("n:")
    readonly property bool isPerson: !isGroup && !isSelf
    readonly property string aci: Sigmo.aciOfThread(threadId)
    property var contact: Sigmo.contact(aci)
    property var identity: isPerson ? Sigmo.identity(aci) : ({})
    // A group member whose profile was not fetched yet is only known to the group.
    readonly property string name: thread.title || (isPerson ? Sigmo.contactName(aci, contact.name || membership.name || "") : "")
    readonly property string avatar: thread.avatar || (isPerson ? Sigmo.contactAvatar(aci, contact.avatar || "") : "")
    readonly property bool blocked: !!(isPerson ? contact.blocked || thread.blocked : thread.blocked)
    // The group of the page (isGroup) or the one the person was reached from.
    readonly property string group: isGroup ? threadId : groupId
    readonly property bool groupAdmin: members.iAmAdmin && !(isGroup ? thread : Sigmo.thread(group)).left
    // Row of the person in groupId ({} when they are not or no longer in it).
    readonly property var membership: {
        members.memberCount; // re-evaluate when the group reloads
        return isPerson && groupId ? members.member(aci) : {};
    }
    readonly property bool inGroup: membership.aci !== undefined
    readonly property int expireTimer: thread.expire_timer || 0

    title: isGroup ? i18nc("@title", "Group details") : isPerson && !hasThread ? i18nc("@title", "Contact details") : i18nc("@title", "Chat details")

    GroupMemberModel {
        id: members
        group: page.group
    }

    Connections {
        target: Sigmo
        function onCoreEvent(type, payload) {
            if ((type === "thread_updated" || type === "group_updated") && payload.thread
                    && (payload.thread.id === page.threadId || payload.thread === page.threadId))
                page.thread = Sigmo.thread(page.threadId);
        }
        function onContactsChanged() {
            page.contact = Sigmo.contact(page.aci);
        }
        function onIdentityChanged(aci) {
            if (aci === page.aci)
                page.identity = Sigmo.identity(page.aci);
        }
    }

    // Group changes, block, timer: failures are shown by the window.
    PendingCommand {
        id: command
    }
    // Leaving needs a new admin when we are the last one.
    PendingCommand {
        id: leaveCommand
        handlesErrors: true
        onSucceeded: applicationWindow().closeThread()
        onFailed: (error, text) => {
            if (error.startsWith("last_admin"))
                applicationWindow().openLayer("pages/GroupMembersPage.qml", { threadId: page.threadId, pickNewAdmin: true });
            else
                applicationWindow().showPassiveNotification(text, "long");
        }
    }

    // ---- header: picture, name, description or number, message button
    ColumnLayout {
        Layout.fillWidth: true
        Layout.topMargin: Kirigami.Units.gridUnit
        spacing: Kirigami.Units.smallSpacing

        AvatarPicker {
            Layout.alignment: Qt.AlignHCenter
            key: page.threadId
            path: page.avatar
            name: page.name
            editable: page.isGroup && page.groupAdmin && !command.busy
            dialogTitle: i18nc("@title:window", "Choose group picture")
            onChosen: localPath => command.run(Sigmo.updateGroup(page.threadId, { avatar: localPath }))
            onRemoved: command.run(Sigmo.updateGroup(page.threadId, { avatar: "" }))
        }
        Kirigami.Heading {
            Layout.fillWidth: true
            Layout.topMargin: Kirigami.Units.largeSpacing
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.Wrap
            level: 2
            text: page.name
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
        // "About" from the person's profile.
        QQC2.Label {
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.gridUnit
            Layout.rightMargin: Kirigami.Units.gridUnit
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.Wrap
            visible: page.isPerson && text.length > 0
            text: [page.contact.about_emoji || "", page.contact.about || ""].filter(s => s).join(" ")
        }
        // A person reached from elsewhere (a group); invitations may not carry an ACI yet.
        QQC2.Button {
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: Kirigami.Units.largeSpacing
            implicitHeight: Style.touchTarget
            visible: page.isPerson && Sigmo.activeThread !== page.threadId && !page.membership.pending
            icon.name: "dialog-messages"
            text: i18nc("@action:button", "Send message")
            onClicked: applicationWindow().openThread(page.threadId)
        }
        BusyBar {
            Layout.fillWidth: true
            running: command.busy || leaveCommand.busy
        }
    }

    // ---- the person in the group they were reached from
    FormCard.FormHeader {
        visible: page.inGroup
        title: i18nc("@title:group", "In this group")
    }
    FormCard.FormCard {
        visible: page.inGroup
        FormCard.FormTextDelegate {
            icon.name: page.membership.isAdmin ? "user-group-properties" : "user"
            text: page.membership.pending ? i18nc("group role", "Invited") : page.membership.isAdmin ? i18nc("group role", "Admin") : i18nc("group role", "Member")
        }
        FormCard.FormDelegateSeparator { visible: page.groupAdmin }
        FormCard.FormButtonDelegate {
            visible: page.groupAdmin
            icon.name: "list-remove-user"
            icon.color: Kirigami.Theme.negativeTextColor
            enabled: !command.busy && Sigmo.registered
            text: page.membership.pending ? i18nc("@action", "Revoke invitation") : i18nc("@action", "Remove from group")
            onClicked: removeDialog.open()
        }
    }

    // ---- notifications
    FormCard.FormHeader {
        visible: page.hasThread && !page.isSelf
        title: i18nc("@title:group", "Notifications")
    }
    FormCard.FormCard {
        visible: page.hasThread && !page.isSelf
        FormCard.FormButtonDelegate {
            icon.name: page.thread.muted ? "notifications-disabled" : "notifications"
            text: i18nc("@label", "Notifications")
            description: page.thread.muted ? Sigmo.formatMuteUntil(page.thread.muted_until || 0) : i18nc("notifications of a chat", "On")
            onClicked: muteSheet.open()
        }
    }

    // ---- group
    FormCard.FormHeader {
        visible: page.isGroup
        title: i18nc("@title:group", "Group")
    }
    FormCard.FormCard {
        visible: page.isGroup
        FormCard.FormButtonDelegate {
            icon.name: "group"
            text: i18ncp("@action", "%1 member", "%1 members", members.memberCount)
            description: [members.pendingCount > 0 ? i18np("%1 invitation open", "%1 invitations open", members.pendingCount) : "",
                          members.requestingCount > 0 ? i18np("%1 request to join", "%1 requests to join", members.requestingCount) : ""]
                         .filter(t => t.length > 0).join(" · ")
            onClicked: applicationWindow().openLayer("pages/GroupMembersPage.qml", { threadId: page.threadId })
        }
        FormCard.FormDelegateSeparator { visible: page.groupAdmin }
        FormCard.FormButtonDelegate {
            visible: page.groupAdmin
            icon.name: "list-add-user"
            enabled: Sigmo.registered
            text: i18nc("@action", "Add members")
            onClicked: applicationWindow().openLayer("pages/NewGroupPage.qml", { addToGroup: page.threadId, existing: members.memberAcis })
        }
        FormCard.FormDelegateSeparator { visible: page.groupAdmin }
        FormCard.FormButtonDelegate {
            visible: page.groupAdmin
            icon.name: "document-edit"
            text: i18nc("@action", "Edit name and description")
            enabled: !command.busy && Sigmo.registered
            onClicked: editDialog.open()
        }
        FormCard.FormDelegateSeparator { visible: page.groupAdmin && members.inviteLink.length > 0 }
        FormCard.FormButtonDelegate {
            visible: page.groupAdmin && members.inviteLink.length > 0
            icon.name: "insert-link"
            text: i18nc("@action", "Invite link")
            description: i18n("Tap to copy. Anyone with the link can ask to join.")
            onClicked: {
                Sigmo.copyToClipboard(members.inviteLink);
                applicationWindow().showConfirmation(i18n("Invite link copied"));
            }
        }
    }

    // ---- contact
    FormCard.FormHeader {
        visible: !!page.identity.safety_number
        title: i18nc("@title:group", "Security")
    }
    FormCard.FormCard {
        visible: !!page.identity.safety_number
        FormCard.FormButtonDelegate {
            icon.name: "security-high"
            text: i18nc("@action", "View safety number")
            onClicked: applicationWindow().openLayer("pages/SafetyNumberPage.qml", { aci: page.aci, name: page.name })
        }
    }

    // ---- disappearing messages
    FormCard.FormHeader {
        visible: page.hasThread && !page.isSelf
        title: i18nc("@title:group", "Disappearing messages")
    }
    FormCard.FormCard {
        visible: page.hasThread && !page.isSelf
        FormCard.FormButtonDelegate {
            icon.name: "chronometer"
            enabled: !command.busy && Sigmo.registered && !page.thread.left && !page.blocked
            text: i18nc("@action", "Timer")
            description: page.expireTimer > 0 ? i18n("New messages disappear %1 after they were seen.", Sigmo.formatExpiry(page.expireTimer))
                                              : i18nc("disappearing messages", "Off")
            onClicked: expiryMenu.open()
        }
    }

    // ---- danger zone
    FormCard.FormHeader {
        title: page.hasThread ? i18nc("@title:group", "Chat") : i18nc("@title:group", "Contact")
    }
    FormCard.FormCard {
        FormCard.FormButtonDelegate {
            visible: page.hasThread
            icon.name: page.thread.archived ? "archive-extract" : "archive-insert"
            text: page.thread.archived ? i18nc("@action", "Unarchive chat") : i18nc("@action", "Archive chat")
            onClicked: command.run(Sigmo.archiveThread(page.threadId, !page.thread.archived))
        }
        FormCard.FormDelegateSeparator { visible: page.hasThread }
        FormCard.FormButtonDelegate {
            visible: !page.isSelf
            icon.name: "im-ban-user"
            icon.color: Kirigami.Theme.negativeTextColor
            enabled: !command.busy && Sigmo.registered
            text: page.blocked ? i18nc("@action", "Unblock") : page.isGroup ? i18nc("@action", "Block group") : i18nc("@action", "Block contact")
            onClicked: page.blocked ? command.run(Sigmo.setBlocked(page.threadId, false)) : blockDialog.open()
        }
        FormCard.FormButtonDelegate {
            visible: page.isGroup && !page.thread.left
            icon.name: "system-log-out"
            icon.color: Kirigami.Theme.negativeTextColor
            enabled: !leaveCommand.busy && Sigmo.registered
            text: i18nc("@action", "Leave group")
            onClicked: leaveDialog.open()
        }
        FormCard.FormButtonDelegate {
            visible: page.hasThread
            icon.name: "edit-delete"
            icon.color: Kirigami.Theme.negativeTextColor
            text: i18nc("@action", "Delete chat history")
            onClicked: applicationWindow().confirmDeleteThread(page.threadId)
        }
    }

    Item { implicitHeight: Kirigami.Units.gridUnit }

    // ---- sheets and dialogs
    MuteSheet {
        id: muteSheet
        threadId: page.threadId
        muted: !!page.thread.muted
    }

    ActionSheet {
        id: expiryMenu
        title: i18nc("@title", "Disappearing messages")
        Instantiator {
            model: Sigmo.expiryChoices()
            delegate: Kirigami.Action {
                required property var modelData
                text: modelData.text
                icon.name: page.expireTimer === modelData.seconds ? "checkmark" : ""
                onTriggered: if (modelData.seconds !== page.expireTimer) command.run(Sigmo.setExpiry(page.threadId, modelData.seconds))
            }
            onObjectAdded: (index, object) => expiryMenu.actions.push(object)
        }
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
                command.run(Sigmo.updateGroup(page.threadId, changes));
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
                    leaveDialog.close();
                    leaveCommand.run(Sigmo.leaveGroup(page.threadId));
                }
            }
        ]
    }

    Kirigami.PromptDialog {
        id: blockDialog
        title: page.isGroup ? i18nc("@title:dialog", "Block group?") : i18nc("@title:dialog", "Block %1?", page.name)
        subtitle: page.isGroup ? i18n("You will leave the group and no longer receive its messages or invitations.")
                               : i18n("Blocked people cannot call you or send you messages.")
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Block")
                icon.name: "im-ban-user"
                onTriggered: {
                    blockDialog.close();
                    command.run(Sigmo.setBlocked(page.threadId, true));
                }
            }
        ]
    }

    Kirigami.PromptDialog {
        id: removeDialog
        title: page.membership.pending ? i18nc("@title:dialog", "Revoke the invitation of %1?", page.name)
                                       : i18nc("@title:dialog", "Remove %1 from the group?", page.name)
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: page.membership.pending ? i18nc("@action:button", "Revoke") : i18nc("@action:button", "Remove")
                icon.name: "list-remove-user"
                onTriggered: {
                    removeDialog.close();
                    command.run(Sigmo.removeGroupMember(page.groupId, page.aci));
                }
            }
        ]
    }
}

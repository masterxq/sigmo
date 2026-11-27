// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// Members of a group (a list, so large groups stay fast). With pickNewAdmin set, a tap on a member chooses them
// as the new admin and leaves the group.
Kirigami.ScrollablePage {
    id: page

    property string threadId
    property bool pickNewAdmin: false
    readonly property bool admin: members.iAmAdmin && !Sigmo.thread(threadId).left

    title: pickNewAdmin ? i18nc("@title", "Choose a new admin") : i18ncp("@title", "%1 member", "%1 members", members.memberCount)

    GroupMemberModel {
        id: members
        group: page.threadId
    }

    PendingCommand {
        id: command
        onSucceeded: if (page.pickNewAdmin) applicationWindow().closeThread()
    }

    actions: [
        Kirigami.Action {
            visible: page.admin && !page.pickNewAdmin
            icon.name: "list-add-user"
            text: i18nc("@action", "Add members")
            onTriggered: applicationWindow().openLayer("pages/NewGroupPage.qml", { addToGroup: page.threadId, existing: members.memberAcis })
        }
    ]

    header: QQC2.Label {
        visible: page.pickNewAdmin
        padding: Kirigami.Units.largeSpacing
        wrapMode: Text.Wrap
        text: i18n("You are the only admin. Choose who manages the group after you leave.")
    }

    footer: BusyBar {
        running: command.busy
    }

    ListView {
        id: list
        model: members
        delegate: ContactDelegate {
            required property string aci
            required property string avatar
            required property bool isAdmin
            required property bool pending
            required property bool isSelf
            required name
            required subtitle
            avatarKey: "c:" + aci
            avatarPath: avatar
            visible: !page.pickNewAdmin || (!isSelf && !pending)
            height: visible ? implicitHeight : 0
            enabled: !isSelf && !command.busy
            opacity: pending ? 0.6 : 1
            trailingText: isAdmin ? i18nc("group role", "Admin") : ""
            onClicked: {
                if (page.pickNewAdmin) {
                    command.run(Sigmo.leaveGroup(page.threadId, aci));
                    return;
                }
                memberSheet.member = { aci: aci, name: name, pending: pending };
                memberSheet.open();
            }
        }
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
                onTriggered: command.run(Sigmo.removeGroupMember(page.threadId, memberSheet.member.aci))
            }
        ]
    }
}

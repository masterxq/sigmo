// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// Members of a group (a list, so large groups stay fast). A tap on a member shows them (ChatDetailsPage); with
// pickNewAdmin set it chooses them as the new admin and leaves the group. Admins answer requests to join (invite
// link with approval) here.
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
        objectName: "memberList"
        model: members
        delegate: ContactDelegate {
            required property string aci
            required property string avatar
            required property bool isAdmin
            required property bool pending
            required property bool isSelf
            required property bool requesting
            required name
            required subtitle
            avatarKey: "c:" + aci
            avatarPath: avatar
            visible: !page.pickNewAdmin || (!isSelf && !pending && !requesting)
            height: visible ? implicitHeight : 0
            enabled: !isSelf && !command.busy
            opacity: pending || requesting ? 0.6 : 1
            trailingText: isAdmin ? i18nc("group role", "Admin") : ""
            onClicked: {
                if (page.pickNewAdmin)
                    command.run(Sigmo.leaveGroup(page.threadId, aci));
                else if (requesting && page.admin)
                    requestDialog.ask(aci, name);
                else
                    applicationWindow().openPerson(aci, page.threadId);
            }
        }
    }

    Kirigami.PromptDialog {
        id: requestDialog
        property string aci
        function ask(aci, name) {
            requestDialog.aci = aci;
            title = i18nc("@title:dialog", "Request to join");
            subtitle = i18n("%1 asks to join the group through the group link.", name);
            open();
        }
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Decline")
                icon.name: "dialog-cancel"
                onTriggered: {
                    requestDialog.close();
                    command.run(Sigmo.answerJoinRequest(page.threadId, requestDialog.aci, false));
                }
            },
            Kirigami.Action {
                text: i18nc("@action:button", "Approve")
                icon.name: "dialog-ok-apply"
                onTriggered: {
                    requestDialog.close();
                    command.run(Sigmo.answerJoinRequest(page.threadId, requestDialog.aci, true));
                }
            }
        ]
    }
}

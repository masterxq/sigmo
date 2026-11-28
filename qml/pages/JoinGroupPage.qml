// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// A group invite link (from a message, the browser or pasted): what the group shows to link holders, then join
// it, or ask to join where an admin approves new members.
Kirigami.ScrollablePage {
    id: page

    property string link
    // group_link_info result: {group, title, description, avatar, member_count, approval, state}
    property var info: null
    property string error: ""

    title: i18nc("@title", "Group link")

    Component.onCompleted: load()

    function load() {
        error = "";
        info = null;
        infoCommand.run(Sigmo.groupLinkInfo(link));
    }

    PendingCommand {
        id: infoCommand
        handlesErrors: true
        onSucceeded: data => page.info = data
        onFailed: (error, text) => page.error = text
    }

    PendingCommand {
        id: joinCommand
        handlesErrors: true
        onSucceeded: data => applicationWindow().openThread(data.thread)
        onFailed: (error, text) => page.error = text
    }

    footer: BusyBar {
        running: infoCommand.busy || joinCommand.busy
    }

    ColumnLayout {
        spacing: Kirigami.Units.largeSpacing

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.error.length > 0
            type: Kirigami.MessageType.Error
            text: page.error
            actions: [
                Kirigami.Action {
                    visible: !page.info
                    text: i18nc("@action:button", "Try again")
                    icon.name: "view-refresh"
                    onTriggered: page.load()
                }
            ]
        }

        QQC2.BusyIndicator {
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: Kirigami.Units.gridUnit * 2
            visible: infoCommand.busy
            running: visible
        }

        ColumnLayout {
            visible: !!page.info
            Layout.fillWidth: true
            Layout.maximumWidth: Kirigami.Units.gridUnit * 24
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: Kirigami.Units.gridUnit
            spacing: Kirigami.Units.largeSpacing

            ThreadAvatar {
                Layout.alignment: Qt.AlignHCenter
                implicitWidth: Kirigami.Units.gridUnit * 6
                key: page.info ? page.info.group : "g:"
                path: page.info ? page.info.avatar : ""
                name: page.info ? page.info.title : ""
            }
            Kirigami.Heading {
                Layout.fillWidth: true
                level: 2
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.Wrap
                text: page.info ? page.info.title : ""
            }
            QQC2.Label {
                Layout.fillWidth: true
                horizontalAlignment: Text.AlignHCenter
                color: Kirigami.Theme.disabledTextColor
                text: page.info ? i18np("Group with %1 member", "Group with %1 members", page.info.member_count) : ""
            }
            QQC2.Label {
                Layout.fillWidth: true
                visible: text.length > 0
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.Wrap
                text: page.info ? page.info.description : ""
            }
            QQC2.Label {
                Layout.fillWidth: true
                Layout.topMargin: Kirigami.Units.largeSpacing
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.Wrap
                font.pointSize: Style.smallPt
                color: Kirigami.Theme.disabledTextColor
                text: {
                    if (!page.info)
                        return "";
                    switch (page.info.state) {
                    case "member":
                        return i18n("You are a member of this group.");
                    case "requested":
                        return i18n("You asked to join. An admin of the group has to approve your request.");
                    }
                    return page.info.approval
                           ? i18n("An admin of the group has to approve your request before you can read and write in the group. The members see your name and profile picture.")
                           : i18n("When you join, the members see your name and profile picture.");
                }
            }
            QQC2.Button {
                Layout.alignment: Qt.AlignHCenter
                Layout.topMargin: Kirigami.Units.largeSpacing
                objectName: "joinButton"
                implicitHeight: Style.touchTarget
                enabled: !joinCommand.busy
                icon.name: page.info && page.info.state === "none" ? "list-add-user" : "go-next"
                text: !page.info ? ""
                      : page.info.state !== "none" ? i18nc("@action:button", "Open chat")
                      : page.info.approval ? i18nc("@action:button", "Ask to join")
                      : i18nc("@action:button", "Join group")
                onClicked: {
                    page.error = "";
                    if (page.info.state === "member")
                        applicationWindow().openThread(page.info.group);
                    else
                        joinCommand.run(Sigmo.joinGroup(page.link));
                }
            }
        }
    }
}

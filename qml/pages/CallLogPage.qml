// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// The call log (CallLogModel), newest first. A tap on a row opens the chat, its button calls again (the same kind
// of call); long press: call, video call, open chat, delete. "Clear call log" removes everything, also on the other
// own devices.
Kirigami.ScrollablePage {
    id: page

    readonly property var win: applicationWindow()

    title: i18nc("@title", "Calls")
    padding: 0
    Kirigami.Theme.colorSet: Kirigami.Theme.View
    Kirigami.Theme.inherit: false

    actions: [
        Kirigami.Action {
            icon.name: "edit-clear-history"
            text: i18nc("@action", "Clear call log")
            enabled: calls.count > 0
            displayHint: Kirigami.DisplayHint.AlwaysHide
            onTriggered: clearDialog.open()
        }
    ]

    // A person, or a group (joins its call or starts one that rings).
    function canCall(row) {
        return Sigmo.call.available && Sigmo.registered && (row.threadId.startsWith("c:") || row.threadId.startsWith("g:"));
    }

    CallLogModel {
        id: calls
    }

    ListView {
        id: list
        objectName: "callList"
        model: calls
        currentIndex: -1
        reuseItems: true
        onAtYEndChanged: if (atYEnd && calls.hasOlder) Qt.callLater(calls.loadOlder)

        delegate: QQC2.ItemDelegate {
            id: row
            required property int index
            required property string threadId
            required property string callId
            required property string title
            required property string avatar
            required property bool incoming
            required property bool video
            required property string outcome
            required property var durationMs
            required property string timeText
            required property bool group
            // Rang here and was not taken (a group call that only ran is no missed one).
            readonly property bool missed: incoming && outcome !== "accepted" && outcome !== "started"

            width: ListView.view.width
            implicitHeight: Math.round(Kirigami.Units.gridUnit * 3.6)
            leftPadding: Kirigami.Units.largeSpacing
            rightPadding: Kirigami.Units.smallSpacing
            Accessible.name: title
            onClicked: page.win.openThread(threadId)
            onPressAndHold: {
                rowSheet.row = row;
                rowSheet.open();
            }
            TapHandler {
                acceptedButtons: Qt.RightButton
                acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
                onTapped: {
                    rowSheet.row = row;
                    rowSheet.open();
                }
            }

            contentItem: RowLayout {
                spacing: Kirigami.Units.largeSpacing
                ThreadAvatar {
                    Layout.preferredWidth: Math.round(Kirigami.Units.gridUnit * 2.4)
                    Layout.preferredHeight: Layout.preferredWidth
                    key: row.threadId
                    path: row.avatar
                    name: row.title
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0
                    QQC2.Label {
                        Layout.fillWidth: true
                        text: row.title
                        color: row.missed ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.textColor
                        font.weight: Font.DemiBold
                        elide: Text.ElideRight
                    }
                    RowLayout {
                        spacing: Kirigami.Units.smallSpacing
                        Kirigami.Icon {
                            source: row.missed ? "call-missed" : row.incoming ? "call-incoming" : "call-outgoing"
                            color: row.missed ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.disabledTextColor
                            implicitWidth: Kirigami.Units.iconSizes.small
                            implicitHeight: implicitWidth
                        }
                        QQC2.Label {
                            Layout.fillWidth: true
                            font.pointSize: Style.smallPt
                            color: Kirigami.Theme.disabledTextColor
                            elide: Text.ElideRight
                            text: {
                                const kind = row.group ? (row.outcome === "missed" ? i18n("Missed group call")
                                                          : row.outcome === "declined" ? i18n("Declined group call")
                                                          : row.incoming ? i18n("Group call") : i18n("You started a group call"))
                                           : row.missed ? (row.video ? i18n("Missed video call") : i18n("Missed call"))
                                           : row.incoming ? (row.video ? i18n("Incoming video call") : i18n("Incoming call"))
                                           : (row.video ? i18n("Outgoing video call") : i18n("Outgoing call"));
                                const parts = [kind, row.timeText];
                                if (row.outcome === "accepted" && row.durationMs > 0)
                                    parts.push(Style.formatDuration(row.durationMs));
                                return parts.join(" · ");
                            }
                        }
                    }
                }
                QQC2.ToolButton {
                    objectName: "callAgainButton"
                    visible: page.canCall(row)
                    implicitWidth: Style.touchTarget
                    implicitHeight: Style.touchTarget
                    icon.name: row.video ? "camera-video" : "call-start"
                    display: QQC2.AbstractButton.IconOnly
                    text: row.video ? i18nc("@action:button", "Video call") : i18nc("@action:button", "Call")
                    onClicked: Sigmo.call.start(row.threadId, row.video)
                }
            }
        }

        Kirigami.PlaceholderMessage {
            anchors.centerIn: parent
            width: parent.width - Kirigami.Units.gridUnit * 4
            visible: list.count === 0
            icon.name: "call-start"
            text: i18n("No calls yet")
            explanation: Sigmo.call.available ? i18n("Start a call with the phone button in a chat.") : ""
        }
    }

    ActionSheet {
        id: rowSheet
        objectName: "callSheet"
        property var row: null
        title: row ? row.title : ""
        actions: [
            Kirigami.Action {
                icon.name: "call-start"
                text: i18nc("@action", "Call")
                visible: !!rowSheet.row && page.canCall(rowSheet.row)
                onTriggered: Sigmo.call.start(rowSheet.row.threadId, false)
            },
            Kirigami.Action {
                icon.name: "camera-video"
                text: i18nc("@action", "Video call")
                visible: !!rowSheet.row && page.canCall(rowSheet.row)
                onTriggered: Sigmo.call.start(rowSheet.row.threadId, true)
            },
            Kirigami.Action {
                icon.name: "dialog-messages"
                text: i18nc("@action", "Open chat")
                onTriggered: page.win.openThread(rowSheet.row.threadId)
            },
            Kirigami.Action {
                icon.name: "edit-delete"
                icon.color: Kirigami.Theme.negativeTextColor
                text: i18nc("@action", "Delete from call log")
                onTriggered: Sigmo.call.deleteLogEntries([rowSheet.row.callId])
            }
        ]
    }

    Kirigami.PromptDialog {
        id: clearDialog
        title: i18nc("@title:dialog", "Clear call log?")
        subtitle: i18n("All calls are removed from the call log and from the chats, here and on your other devices.")
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Clear")
                icon.name: "edit-clear-history"
                onTriggered: {
                    clearDialog.close();
                    Sigmo.call.clearLog();
                }
            }
        ]
    }
}

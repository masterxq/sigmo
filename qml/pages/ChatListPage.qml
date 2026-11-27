// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// Conversation list. In wide windows it can shrink to a rail of avatars or disappear (see Main.listMode).
Kirigami.Page {
    id: page

    readonly property var win: applicationWindow()
    readonly property bool rail: win.twoColumns && win.listMode === "rail"
    readonly property bool hiddenColumn: win.twoColumns && win.listMode === "hidden"
    property bool searching: false
    property bool showArchive: false
    property bool showCalls: false

    title: showArchive ? i18nc("@title", "Archived chats") : i18nc("@title", "Chats")
    padding: 0
    globalToolBarStyle: Kirigami.ApplicationHeaderStyle.None
    Kirigami.Theme.colorSet: Kirigami.Theme.View
    Kirigami.Theme.inherit: false

    // Column width in wide mode (DynamicColumns uses implicitWidth); animated when collapsing.
    property real columnWidth: !win.twoColumns ? win.listWidth : rail ? win.railWidth : hiddenColumn ? 0 : win.listWidth
    Behavior on columnWidth {
        enabled: page.win.twoColumns
        NumberAnimation { duration: Kirigami.Units.longDuration; easing.type: Easing.OutCubic }
    }

    onShowArchiveChanged: {
        searching = false;
        threads.archived = showArchive;
    }

    ThreadListModel {
        id: threads
        filterText: page.searching ? searchField.text : ""
    }

    function threadMenu(row) {
        const t = threads.get(row);
        threadSheet.thread = t;
        threadSheet.open();
    }

    header: QQC2.ToolBar {
        visible: !page.rail
        height: visible ? implicitHeight : 0
        leftPadding: Kirigami.Units.largeSpacing
        rightPadding: Kirigami.Units.smallSpacing

        contentItem: RowLayout {
            spacing: Kirigami.Units.smallSpacing

            QQC2.ToolButton {
                implicitWidth: Style.touchTarget
                implicitHeight: Style.touchTarget
                visible: page.showArchive
                icon.name: "go-previous"
                display: QQC2.AbstractButton.IconOnly
                text: i18nc("@action:button", "Back")
                onClicked: page.showArchive = false
            }

            // Own profile picture leads to the profile.
            QQC2.AbstractButton {
                visible: !page.showArchive && !page.searching
                // touch area of a finger, picture a bit smaller
                implicitWidth: Style.touchTarget
                implicitHeight: implicitWidth
                padding: Math.max(0, Math.round((Style.touchTarget - Kirigami.Units.gridUnit * 2) / 2))
                Accessible.name: i18nc("@action:button", "Profile")
                onClicked: applicationWindow().openLayer("pages/ProfilePage.qml")
                contentItem: ThreadAvatar {
                    key: "c:" + Sigmo.aci
                    path: Sigmo.profile.avatar || ""
                    name: Sigmo.profile.name || ""
                }
            }

            Kirigami.Heading {
                visible: !page.searching
                Layout.fillWidth: true
                Layout.leftMargin: Kirigami.Units.smallSpacing
                level: 1
                text: page.showCalls ? i18nc("@title", "Calls") : page.title
                elide: Text.ElideRight
            }

            Kirigami.SearchField {
                id: searchField
                visible: page.searching
                Layout.fillWidth: true
                onVisibleChanged: if (visible) forceActiveFocus()
                Keys.onEscapePressed: page.searching = false
            }

            QQC2.ToolButton {
                implicitWidth: Style.touchTarget
                implicitHeight: Style.touchTarget
                visible: !page.showCalls
                icon.name: page.searching ? "dialog-close" : "search"
                display: QQC2.AbstractButton.IconOnly
                text: page.searching ? i18nc("@action:button", "Close search") : i18nc("@action:button", "Search")
                QQC2.ToolTip.text: text
                QQC2.ToolTip.visible: hovered
                onClicked: {
                    page.searching = !page.searching;
                    if (!page.searching)
                        searchField.text = "";
                }
            }

            QQC2.ToolButton {
                implicitWidth: Style.touchTarget
                implicitHeight: Style.touchTarget
                visible: win.twoColumns && win.chatPage !== null
                icon.name: "sidebar-collapse-left"
                display: QQC2.AbstractButton.IconOnly
                text: i18nc("@action:button", "Collapse list")
                QQC2.ToolTip.text: text
                QQC2.ToolTip.visible: hovered
                onClicked: win.listMode = win.uiSettings.collapseTo === "hidden" ? "hidden" : "rail"
            }

            QQC2.ToolButton {
                implicitWidth: Style.touchTarget
                implicitHeight: Style.touchTarget
                icon.name: "overflow-menu"
                display: QQC2.AbstractButton.IconOnly
                text: i18nc("@action:button", "More")
                onClicked: mainMenu.open()
            }
        }
    }

    ActionSheet {
        id: mainMenu
        actions: [
            Kirigami.Action {
                icon.name: "group"
                text: i18nc("@action", "New group")
                onTriggered: applicationWindow().openLayer("pages/NewGroupPage.qml")
            },
            Kirigami.Action {
                icon.name: "archive-extract"
                text: page.showArchive ? i18nc("@action", "Back to chats") : i18nc("@action", "Archived chats (%1)", threads.otherCount)
                visible: page.showArchive || threads.otherCount > 0
                onTriggered: page.showArchive = !page.showArchive
            },
            Kirigami.Action {
                icon.name: "computer-laptop"
                text: i18nc("@action", "Linked devices")
                onTriggered: applicationWindow().openLayer("pages/LinkedDevicesPage.qml")
            },
            Kirigami.Action {
                icon.name: "configure"
                text: i18nc("@action", "Settings")
                onTriggered: applicationWindow().openLayer("pages/SettingsPage.qml")
            }
        ]
    }

    ActionSheet {
        id: threadSheet
        objectName: "threadSheet"
        property var thread: ({})
        readonly property bool isMuted: (thread.muted_until || 0) < 0 || (thread.muted_until || 0) > Sigmo.now()
        title: thread.kind === "self" ? i18n("Note to Self") : (thread.title || "")
        actions: [
            Kirigami.Action {
                icon.name: "mail-mark-read"
                text: i18nc("@action", "Mark as read")
                visible: (threadSheet.thread.unread || 0) > 0
                onTriggered: Sigmo.markRead(threadSheet.thread.id, threadSheet.thread.last_ts)
            },
            Kirigami.Action {
                icon.name: threadSheet.isMuted ? "notifications" : "notifications-disabled"
                text: threadSheet.isMuted ? i18nc("@action", "Unmute") : i18nc("@action", "Mute")
                onTriggered: Sigmo.muteThread(threadSheet.thread.id, threadSheet.isMuted ? 0 : -1)
            },
            Kirigami.Action {
                icon.name: threadSheet.thread.archived ? "archive-extract" : "archive-insert"
                text: threadSheet.thread.archived ? i18nc("@action", "Unarchive") : i18nc("@action", "Archive")
                onTriggered: Sigmo.archiveThread(threadSheet.thread.id, !threadSheet.thread.archived)
            },
            Kirigami.Action {
                icon.name: "edit-delete"
                icon.color: Kirigami.Theme.negativeTextColor
                text: i18nc("@action", "Delete chat…")
                onTriggered: {
                    deleteDialog.thread = threadSheet.thread;
                    deleteDialog.open();
                }
            }
        ]
    }

    Kirigami.PromptDialog {
        id: deleteDialog
        property var thread: ({})
        title: i18nc("@title:dialog", "Delete chat?")
        subtitle: i18n("The history of this chat will be deleted from this device. Other devices are not affected.")
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Delete")
                icon.name: "edit-delete"
                onTriggered: {
                    if (Sigmo.activeThread === deleteDialog.thread.id)
                        applicationWindow().closeThread();
                    Sigmo.deleteThread(deleteDialog.thread.id);
                    deleteDialog.close();
                }
            }
        ]
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        // Connection state, only when something is off.
        Rectangle {
            Layout.fillWidth: true
            visible: !page.rail && Sigmo.connectionState !== "online" && Sigmo.connectionState !== ""
            implicitHeight: connRow.implicitHeight + Kirigami.Units.smallSpacing * 2
            color: Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Kirigami.Theme.neutralTextColor, 0.15)
            RowLayout {
                id: connRow
                anchors.fill: parent
                anchors.leftMargin: Kirigami.Units.largeSpacing
                anchors.rightMargin: Kirigami.Units.largeSpacing
                QQC2.BusyIndicator {
                    visible: Sigmo.connectionState === "connecting" || Sigmo.connectionState === "draining"
                    running: visible
                    implicitWidth: Kirigami.Units.iconSizes.smallMedium
                    implicitHeight: implicitWidth
                }
                Kirigami.Icon {
                    visible: Sigmo.connectionState === "offline"
                    source: "network-disconnect"
                    implicitWidth: Kirigami.Units.iconSizes.small
                    implicitHeight: implicitWidth
                }
                QQC2.Label {
                    Layout.fillWidth: true
                    font.pointSize: Style.smallPt
                    elide: Text.ElideRight
                    text: Sigmo.connectionState === "connecting" ? i18n("Connecting…")
                        : Sigmo.connectionState === "draining" ? i18n("Fetching messages…")
                        : Sigmo.connectionError.length > 0 ? i18n("Offline: %1", Sigmo.connectionError)
                        : i18n("Offline. Messages will be sent when the connection is back.")
                }
            }
        }

        // Sending is held until a captcha is solved.
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: !page.rail && Sigmo.sendCaptchaToken.length > 0
            position: Kirigami.InlineMessage.Position.Header
            type: Kirigami.MessageType.Warning
            text: i18n("Signal wants a verification before your messages can be sent.")
            actions: [
                Kirigami.Action {
                    text: i18nc("@action:button", "Verify")
                    onTriggered: applicationWindow().openCaptchaDialog()
                }
            ]
        }

        // ---- full list
        QQC2.ScrollView {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: !page.rail && !page.showCalls
            QQC2.ScrollBar.horizontal.policy: QQC2.ScrollBar.AlwaysOff

            ListView {
                id: list
                objectName: "threadList"
                model: threads
                clip: true
                currentIndex: -1
                reuseItems: true
                delegate: ThreadDelegate {
                    current: Sigmo.activeThread === threadId && win.twoColumns
                    onClicked: applicationWindow().openThread(threadId)
                    onLongPressed: page.threadMenu(index)
                }

                footer: QQC2.ItemDelegate {
                    width: ListView.view.width
                    visible: !page.showArchive && !page.searching && threads.otherCount > 0
                    height: visible ? implicitHeight : 0
                    implicitHeight: Style.touchTarget
                    leftPadding: Kirigami.Units.largeSpacing * 2
                    icon.name: "archive-insert"
                    text: i18nc("@action", "Archived chats (%1)", threads.otherCount)
                    onClicked: page.showArchive = true
                }

                Kirigami.PlaceholderMessage {
                    anchors.centerIn: parent
                    width: parent.width - Kirigami.Units.gridUnit * 4
                    visible: list.count === 0
                    icon.name: page.searching ? "search" : "dialog-messages"
                    text: page.searching ? i18n("No matches") : page.showArchive ? i18n("No archived chats") : i18n("No chats yet")
                    explanation: page.searching || page.showArchive ? "" : i18n("Start a conversation with the pencil button.")
                }
            }
        }

        // ---- calls (placeholder until calls are implemented)
        Item {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: !page.rail && page.showCalls
            Kirigami.PlaceholderMessage {
                anchors.centerIn: parent
                width: parent.width - Kirigami.Units.gridUnit * 4
                icon.name: "call-start"
                text: i18n("Calls are coming later")
                explanation: i18n("Voice and video calls are not supported yet. Missed calls appear in the chat, and you can answer calls on your phone.")
            }
        }

        // ---- rail: avatars only
        ListView {
            id: railList
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: page.rail
            model: page.rail ? threads : null
            clip: true
            topMargin: Kirigami.Units.smallSpacing
            header: Item {
                width: ListView.view.width
                height: Style.touchTarget + Kirigami.Units.smallSpacing
                QQC2.ToolButton {
                    implicitWidth: Style.touchTarget
                    implicitHeight: Style.touchTarget
                    anchors.centerIn: parent
                    icon.name: "sidebar-expand-left"
                    display: QQC2.AbstractButton.IconOnly
                    text: i18nc("@action:button", "Show chat list")
                    QQC2.ToolTip.text: text
                    QQC2.ToolTip.visible: hovered
                    onClicked: win.listMode = "full"
                }
            }
            delegate: QQC2.AbstractButton {
                id: railItem
                required property string threadId
                required property string title
                required property string avatar
                required property string kind
                required property int unread
                required property bool muted
                width: ListView.view.width
                height: Math.round(Kirigami.Units.gridUnit * 3.4)
                Accessible.name: title
                QQC2.ToolTip.text: kind === "self" ? i18n("Note to Self") : title
                QQC2.ToolTip.visible: hovered
                QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay
                onClicked: applicationWindow().openThread(threadId)
                onPressAndHold: win.listMode = "full"

                Rectangle {
                    anchors.centerIn: avatarItem
                    width: avatarItem.width + 6
                    height: width
                    radius: width / 2
                    color: "transparent"
                    border.width: 2
                    border.color: Style.accent
                    visible: Sigmo.activeThread === railItem.threadId
                }
                ThreadAvatar {
                    id: avatarItem
                    anchors.centerIn: parent
                    width: Math.round(Kirigami.Units.gridUnit * 2.5)
                    height: width
                    key: railItem.threadId
                    path: railItem.avatar
                    name: railItem.title
                }
                UnreadBadge {
                    anchors.right: avatarItem.right
                    anchors.top: avatarItem.top
                    anchors.rightMargin: -Kirigami.Units.smallSpacing
                    anchors.topMargin: -Kirigami.Units.smallSpacing
                    count: railItem.unread
                    muted: railItem.muted
                }
            }
        }

        // ---- bottom bar: chats / calls
        Kirigami.NavigationTabBar {
            id: tabBar
            Layout.fillWidth: true
            visible: !page.rail && !page.showArchive
            actions: [
                Kirigami.Action {
                    icon.name: "dialog-messages"
                    text: i18nc("@action:intoolbar", "Chats")
                    checked: !page.showCalls
                    onTriggered: page.showCalls = false
                },
                Kirigami.Action {
                    icon.name: "call-start"
                    text: i18nc("@action:intoolbar", "Calls")
                    checked: page.showCalls
                    onTriggered: page.showCalls = true
                }
            ]
        }
    }

    // Rail: swipe right to open the list, left to hide it.
    DragHandler {
        enabled: page.rail
        target: null
        xAxis.enabled: true
        yAxis.enabled: false
        onActiveChanged: {
            if (active)
                return;
            if (activeTranslation.x > Kirigami.Units.gridUnit * 2)
                win.listMode = "full";
            else if (activeTranslation.x < -Kirigami.Units.gridUnit * 1.5)
                win.listMode = "hidden";
        }
    }

    FloatingActionButton {
        visible: !page.rail && !page.showArchive && !page.showCalls
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        anchors.margins: Kirigami.Units.largeSpacing * 2
        anchors.bottomMargin: (tabBar.visible ? tabBar.height : 0) + Kirigami.Units.largeSpacing * 2
        icon.name: "document-edit"
        text: i18nc("@action:button", "New chat")
        onClicked: applicationWindow().openLayer("pages/NewChatPage.qml")
    }
}

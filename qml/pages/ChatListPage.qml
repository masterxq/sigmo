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
    // A closed search starts empty the next time.
    onSearchingChanged: if (!searching) searchField.text = ""

    // Back (header button; back key or Escape in the search field): first the search, then the archive.
    function goBack() {
        if (searching)
            searching = false;
        else if (showArchive)
            showArchive = false;
    }

    readonly property string searchText: searching ? searchField.text.trim() : ""

    // The system back (navigation bar of the shell) closes the search and the archive like the header's back arrow.
    SystemBack {
        objectName: "listSystemBack"
        active: (page.searching || page.showArchive) && page.isCurrentPage
        onTriggered: page.goBack()
    }

    // Search: matching chats (archived ones too), then people without a chat among them, then messages, as in Signal.
    ThreadListModel {
        id: threads
        filterText: page.searchText
    }
    ContactModel {
        id: contactHits
        filterText: page.searchText
        excluded: page.searchText.length > 0 ? threads.contactAcis : []
    }
    readonly property int contactCount: searchText.length > 0 ? contactHits.count : 0
    MessageSearchModel {
        id: messageHits
        filterText: page.searchText
    }
    readonly property int messageCount: searchText.length > 0 ? messageHits.count : 0

    // Preview tool: search for text, or close the search (empty text).
    function previewSearch(text) {
        searching = text.length > 0;
        searchField.text = text;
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
                objectName: "listBackButton"
                implicitWidth: Style.touchTarget
                implicitHeight: Style.touchTarget
                visible: page.showArchive || page.searching
                icon.name: "go-previous"
                display: QQC2.AbstractButton.IconOnly
                text: i18nc("@action:button", "Back")
                onClicked: page.goBack()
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
                text: page.title
                elide: Text.ElideRight
            }

            // Its own clear button empties it; back closes it.
            Kirigami.SearchField {
                id: searchField
                objectName: "listSearchField"
                visible: page.searching
                Layout.fillWidth: true
                onVisibleChanged: if (visible) forceActiveFocus()
                Keys.onEscapePressed: page.goBack()
                // The back key is a Kirigami shortcut that does nothing on the first page; here it closes the search.
                Keys.onShortcutOverride: event => event.accepted = event.key === Qt.Key_Back
                Keys.onBackPressed: page.goBack()
            }

            QQC2.ToolButton {
                objectName: "listSearchButton"
                visible: !page.searching
                implicitWidth: Style.touchTarget
                implicitHeight: Style.touchTarget
                icon.name: "search"
                display: QQC2.AbstractButton.IconOnly
                text: i18nc("@action:button", "Search")
                QQC2.ToolTip.text: text
                QQC2.ToolTip.visible: hovered
                onClicked: page.searching = true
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
                visible: Sigmo.registered
                onTriggered: applicationWindow().openLayer("pages/NewGroupPage.qml")
            },
            Kirigami.Action {
                icon.name: "archive-extract"
                text: page.showArchive ? i18nc("@action", "Back to chats") : i18nc("@action", "Archived chats (%1)", threads.otherCount)
                visible: page.showArchive || threads.otherCount > 0
                onTriggered: page.showArchive = !page.showArchive
            },
            Kirigami.Action {
                icon.name: "call-start"
                text: i18nc("@action", "Calls")
                visible: Sigmo.call.available
                onTriggered: applicationWindow().openLayer("pages/CallLogPage.qml")
            },
            Kirigami.Action {
                icon.name: "computer-laptop"
                text: i18nc("@action", "Linked devices")
                visible: Sigmo.registered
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
        title: thread.title || ""
        actions: [
            Kirigami.Action {
                icon.name: "mail-mark-read"
                text: i18nc("@action", "Mark as read")
                visible: (threadSheet.thread.unread || 0) > 0
                onTriggered: Sigmo.markRead(threadSheet.thread.id, threadSheet.thread.last_ts)
            },
            Kirigami.Action {
                icon.name: threadSheet.thread.muted ? "notifications" : "notifications-disabled"
                text: threadSheet.thread.muted ? i18nc("@action", "Unmute") : i18nc("@action", "Mute…")
                onTriggered: {
                    if (threadSheet.thread.muted) {
                        Sigmo.muteThread(threadSheet.thread.id, 0);
                    } else {
                        muteSheet.threadId = threadSheet.thread.id;
                        muteSheet.open();
                    }
                }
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
                onTriggered: applicationWindow().confirmDeleteThread(threadSheet.thread.id)
            }
        ]
    }

    MuteSheet {
        id: muteSheet
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        // A call runs while its page is not shown: back to it.
        CallBar {
            objectName: "callBar"
            Layout.fillWidth: true
            visible: !page.rail && Sigmo.call.active && !page.win.callPageShown
            onClicked: page.win.showCall()
        }

        // The service no longer accepts this device: it was unlinked on the phone, or the number was registered on
        // another device. As in Signal Desktop the chats stay readable; nothing can be sent until the device is set
        // up again (the same account keeps the chats) or the chats are removed.
        Kirigami.InlineMessage {
            id: unlinkedBanner
            objectName: "unlinkedBanner"
            Layout.fillWidth: true
            visible: !page.rail && Sigmo.hasAccount && !Sigmo.registered
            position: Kirigami.InlineMessage.Position.Header
            type: Kirigami.MessageType.Warning
            text: Sigmo.primaryDevice
                  ? i18n("Signal no longer accepts this device for %1, probably because the number was registered on another device. You can still read your chats here. To send again, register the number here again or link Sigmo to the other device.", Sigmo.formatPhone(Sigmo.phoneNumber))
                  : i18n("This device was unlinked from your Signal account (%1). You can still read your chats here. To send again, link it to your phone.", Sigmo.formatPhone(Sigmo.phoneNumber))
            actions: [
                Kirigami.Action {
                    visible: Sigmo.primaryDevice
                    icon.name: "contact-new"
                    text: i18nc("@action:button", "Register again")
                    onTriggered: page.win.setUpAgain("register")
                },
                Kirigami.Action {
                    icon.name: "phone"
                    text: Sigmo.primaryDevice ? i18nc("@action:button", "Link") : i18nc("@action:button", "Link again")
                    onTriggered: page.win.setUpAgain("link")
                },
                Kirigami.Action {
                    icon.name: "edit-delete"
                    text: i18nc("@action:button", "Remove chats")
                    onTriggered: page.win.confirmRemoveAccount()
                }
            ]
        }

        // Connection: while connecting or fetching, and when offline although it should not be (in "save battery"
        // mode being offline between checks is normal; the settings show when the next check is).
        Rectangle {
            id: connBanner
            readonly property string state: Sigmo.connectionState
            readonly property bool economical: !!Sigmo.settings && Sigmo.settings.syncMode === "economical"
            Layout.fillWidth: true
            visible: !page.rail && Sigmo.registered && (state === "connecting" || state === "draining"
                                    || (state === "offline" && (Sigmo.connectionError.length > 0 || !economical)))
            implicitHeight: Math.max(connRow.implicitHeight, Style.touchTarget)
            color: Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Kirigami.Theme.neutralTextColor, 0.15)
            RowLayout {
                id: connRow
                anchors.fill: parent
                anchors.leftMargin: Kirigami.Units.largeSpacing
                QQC2.BusyIndicator {
                    visible: connBanner.state !== "offline"
                    running: visible
                    implicitWidth: Kirigami.Units.iconSizes.smallMedium
                    implicitHeight: implicitWidth
                }
                Kirigami.Icon {
                    visible: connBanner.state === "offline"
                    source: "network-disconnect"
                    implicitWidth: Kirigami.Units.iconSizes.small
                    implicitHeight: implicitWidth
                }
                QQC2.Label {
                    Layout.fillWidth: true
                    font.pointSize: Style.smallPt
                    wrapMode: Text.Wrap
                    maximumLineCount: 2
                    elide: Text.ElideRight
                    text: Sigmo.connectionState === "connecting" ? i18n("Connecting…")
                        : Sigmo.connectionState === "draining" ? i18n("Fetching messages…")
                        : Sigmo.connectionError.length > 0 ? i18n("Offline: %1", Sigmo.connectionError)
                        : i18n("Offline. Messages will be sent when the connection is back.")
                }
                QQC2.ToolButton {
                    visible: connBanner.state === "offline"
                    implicitWidth: Style.touchTarget
                    implicitHeight: Style.touchTarget
                    icon.name: "view-refresh"
                    display: QQC2.AbstractButton.IconOnly
                    text: i18nc("@action:button", "Fetch now")
                    onClicked: Sigmo.fetchNow()
                }
            }
        }

        // First sync of a linked device: what comes from the phone, and that old messages do not.
        Kirigami.InlineMessage {
            id: syncBanner
            readonly property var sync: Sigmo.initialSync
            readonly property var kinds: ["contacts", "groups", "blocked", "config"]
            readonly property var failed: kinds.filter(k => sync[k] && sync[k].state === "failed")
            readonly property bool running: kinds.some(k => sync[k] && (sync[k].state === "requested" || sync[k].state === "running"))
            Layout.fillWidth: true
            visible: !page.rail && Sigmo.registered && !Sigmo.primaryDevice && (running || failed.length > 0)
            position: Kirigami.InlineMessage.Position.Header
            type: failed.length > 0 ? Kirigami.MessageType.Warning : Kirigami.MessageType.Information
            text: failed.length > 0 ? i18n("Some data could not be received from your phone. Contacts or groups may be missing.")
                                    : i18n("Getting contacts and groups from your phone… Messages from before linking are not transferred.")
            actions: [
                Kirigami.Action {
                    visible: syncBanner.failed.length > 0
                    icon.name: "view-refresh"
                    text: i18nc("@action:button", "Try Again")
                    onTriggered: syncBanner.failed.forEach(k => Sigmo.requestSync(k))
                }
            ]
        }

        // Sending is held until a captcha is solved.
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: !page.rail && Sigmo.registered && Sigmo.sendCaptchaToken.length > 0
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
            visible: !page.rail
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

                header: Kirigami.ListSectionHeader {
                    width: ListView.view.width
                    visible: list.count > 0 && (page.contactCount > 0 || page.messageCount > 0)
                    height: visible ? implicitHeight : 0
                    text: i18nc("@title:group search results", "Chats")
                }

                footer: ColumnLayout {
                    width: ListView.view.width
                    spacing: 0

                    QQC2.ItemDelegate {
                        Layout.fillWidth: true
                        visible: !page.showArchive && !page.searching && threads.otherCount > 0
                        implicitHeight: Style.touchTarget
                        leftPadding: Kirigami.Units.largeSpacing * 2
                        icon.name: "archive-insert"
                        text: i18nc("@action", "Archived chats (%1)", threads.otherCount)
                        onClicked: page.showArchive = true
                    }

                    // People found by name, number or user name who have no chat in the results; a tap opens
                    // (or starts) the chat with them.
                    Kirigami.ListSectionHeader {
                        Layout.fillWidth: true
                        visible: page.contactCount > 0
                        text: i18nc("@title:group search results", "Contacts")
                    }
                    Repeater {
                        model: page.contactCount > 0 ? contactHits : null
                        delegate: ContactDelegate {
                            required property string aci
                            required property string avatar
                            required name
                            required subtitle
                            Layout.fillWidth: true
                            avatarKey: "c:" + aci
                            avatarPath: avatar
                            onClicked: applicationWindow().openThread(Sigmo.threadForContact(aci))
                        }
                    }

                    // Messages with the text, newest first; a tap opens the chat at the message.
                    Kirigami.ListSectionHeader {
                        Layout.fillWidth: true
                        visible: page.messageCount > 0
                        text: i18nc("@title:group search results", "Messages")
                    }
                    Repeater {
                        model: page.messageCount > 0 ? messageHits : null
                        delegate: ThreadDelegate {
                            required property var messageId
                            required property string author
                            required property var ts
                            Layout.fillWidth: true
                            objectName: "messageHit"
                            highlight: page.searchText
                            onClicked: applicationWindow().openMessage(threadId, author, ts)
                        }
                    }
                }

                Kirigami.PlaceholderMessage {
                    anchors.centerIn: parent
                    width: parent.width - Kirigami.Units.gridUnit * 4
                    visible: list.count === 0 && page.contactCount === 0 && page.messageCount === 0
                    icon.name: page.searching ? "search" : "dialog-messages"
                    text: page.searching ? i18n("No matches") : page.showArchive ? i18n("No archived chats") : i18n("No chats yet")
                    explanation: page.searching || page.showArchive ? ""
                        : Sigmo.primaryDevice ? i18n("Start a conversation with the pencil button.")
                        : i18n("Chats appear here as soon as new messages arrive. Messages from before linking stay on your phone.")
                }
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
                required property int unread
                required property bool muted
                width: ListView.view.width
                height: Math.round(Kirigami.Units.gridUnit * 3.4)
                Accessible.name: title
                QQC2.ToolTip.text: title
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
                    border.color: Style.accentText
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
        visible: !page.rail && !page.showArchive && !page.searching && Sigmo.registered
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        anchors.margins: Kirigami.Units.largeSpacing * 2
        icon.name: "document-edit"
        text: i18nc("@action:button", "New chat")
        onClicked: applicationWindow().openLayer("pages/NewChatPage.qml")
    }
}

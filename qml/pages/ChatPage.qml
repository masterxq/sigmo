// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// One conversation.
Kirigami.Page {
    id: page

    property string threadId
    property var thread: ({})
    readonly property var win: applicationWindow()
    readonly property bool isGroup: threadId.startsWith("g:")
    readonly property bool isSelf: thread.kind === "self"
    readonly property string displayTitle: thread.title || ""
    // Nothing can be sent from an unlinked device (its chats stay readable), a blocked chat or a group we left.
    readonly property bool canWrite: Sigmo.registered && !thread.blocked && !thread.left
    // Calls with someone else or in a group (joins the group's call, or starts one that rings).
    readonly property bool canCall: canWrite && (threadId.startsWith("c:") || isGroup) && Sigmo.call.available
    // The group's running call (thread.group_call), null when none runs or this is no group.
    readonly property var groupCall: isGroup && thread.group_call ? thread.group_call : null
    // Message the menu is open for (model row data).
    property var menuMessage: null
    // Selected messages (model row data, in the order they were selected); selecting while there is one.
    property var selection: []
    readonly property bool selecting: selection.length > 0
    // View-once media opened in another application: seen once the chat is left.
    property var viewOnceOpened: []
    // Search in the chat: hits [{id, author, ts}] newest first, current hit index.
    property bool searching: false
    property string searchQuery: ""
    property var searchHits: []
    property int searchIndex: -1

    function openSearch() {
        searching = true;
        Qt.callLater(() => searchField.forceActiveFocus());
    }
    function closeSearch() {
        searching = false;
        searchQuery = "";
        searchHits = [];
        searchIndex = -1;
        if (typeof searchField !== "undefined" && searchField)
            searchField.text = "";
    }

    // Preview tool: mention suggestions, sticker picker, poll dialog.
    function previewComposer(what) {
        if (what === "mention")
            composer.previewType("@Be");
        else if (what === "stickers")
            composer.openStickers();
        else if (what === "schedule")
            composer.openSchedule();
        else if (what === "scheduled")
            scheduledBar.clicked();
        else if (what === "voice")
            composer.recordVoice();
        else
            composer.openPoll();
        return true;
    }

    // Preview tool: search for text.
    function previewSearch(text) {
        openSearch();
        searchField.text = text;
        runSearch(text);
        return true;
    }
    function runSearch(text) {
        searchQuery = text.trim();
        searchHits = searchQuery.length > 0 ? messages.search(searchQuery) : [];
        searchIndex = searchHits.length > 0 ? 0 : -1;
        showHit();
    }
    function showHit() {
        if (searchIndex < 0 || searchIndex >= searchHits.length)
            return;
        const h = searchHits[searchIndex];
        showMessage(h.author, h.ts);
    }
    // Scrolls to a message and flashes it (search hits).
    function showMessage(author, ts) {
        settleTimer.stop();
        // after pending layout work (a freshly opened chat scrolls to the newest message first)
        Qt.callLater(() => {
            settleTimer.stop();
            page.jumpTo(author, ts, true);
        });
    }
    // older = up in the chat
    function nextHit(older) {
        if (searchHits.length === 0)
            return;
        searchIndex = older ? Math.min(searchHits.length - 1, searchIndex + 1) : Math.max(0, searchIndex - 1);
        showHit();
    }

    // The system back ends the selection, closes the search, then drops a reply or an edit being written, before it
    // leaves the chat.
    SystemBack {
        objectName: "chatSystemBack"
        active: page.isCurrentPage && (page.selecting || page.searching || composer.editing !== null || composer.replyTo !== null)
        onTriggered: {
            if (page.selecting)
                page.clearSelection();
            else if (page.searching)
                page.closeSearch();
            else
                composer.cancel();
        }
    }
    Shortcut {
        sequences: [StandardKey.Cancel]
        enabled: page.visible && page.selecting
        onActivated: page.clearSelection()
    }

    // ---- selection
    function toggleSelected(row) {
        const m = messages.get(row);
        if (!m || !m.id)
            return;
        selection = selection.some(s => s.id === m.id) ? selection.filter(s => s.id !== m.id) : selection.concat([m]);
    }
    function clearSelection() {
        selection = [];
    }
    function copySelection() {
        const texts = selection.slice().sort((a, b) => a.ts - b.ts).filter(m => !m.deleted && (m.body || "").length > 0).map(m => m.body);
        Sigmo.copyToClipboard(texts.join("\n"));
        win.showConfirmation(i18n("Copied"));
        clearSelection();
    }
    // Asks how to delete messages (model row data): for me always, for everyone where all of them allow it.
    function askDelete(list) {
        deleteDialog.load().targets = list;
        deleteDialog.open();
    }

    Shortcut {
        sequences: [StandardKey.Find]
        enabled: page.visible
        onActivated: page.openSearch()
    }

    // Above the messages: the running call (one column, or two with the list folded to a rail or hidden; a full list
    // shows it itself), a call in the group that this device is not in, the search.
    // (Their own conditions: an item in a hidden parent reads as invisible, the header would stay hidden.)
    readonly property bool showCallBar: Sigmo.call.active && (!win.twoColumns || win.listMode !== "full") && !win.callPageShown
    header: ColumnLayout {
        spacing: 0
        visible: page.showCallBar || groupCallBar.wanted || page.searching
        height: visible ? implicitHeight : 0

        CallBar {
            id: callBar
            Layout.fillWidth: true
            visible: page.showCallBar
            onClicked: page.win.showCall()
        }

        GroupCallBar {
            id: groupCallBar
            objectName: "groupCallBar"
            Layout.fillWidth: true
            groupCall: page.groupCall
            canJoin: page.canCall
            onJoin: Sigmo.call.start(page.threadId, false)
        }

        QQC2.ToolBar {
            id: searchBar
            Layout.fillWidth: true
            visible: page.searching
            contentItem: RowLayout {
                spacing: Kirigami.Units.smallSpacing
                Kirigami.SearchField {
                    id: searchField
                    Layout.fillWidth: true
                    placeholderText: i18nc("@info:placeholder", "Search in this chat")
                    delaySearch: true
                    onAccepted: page.runSearch(text)
                    Keys.onEscapePressed: page.closeSearch()
                    Keys.onUpPressed: page.nextHit(true)
                    Keys.onDownPressed: page.nextHit(false)
                }
                QQC2.Label {
                    visible: page.searchQuery.length > 0
                    font.pointSize: Style.smallPt
                    color: Kirigami.Theme.disabledTextColor
                    text: page.searchHits.length === 0 ? i18nc("search in chat", "No results")
                                                       : i18nc("search hit %1 of %2", "%1/%2", page.searchIndex + 1, page.searchHits.length)
                }
                QQC2.ToolButton {
                    implicitWidth: Style.touchTarget
                    implicitHeight: Style.touchTarget
                    icon.name: "go-up"
                    display: QQC2.AbstractButton.IconOnly
                    text: i18nc("@action:button", "Older result")
                    enabled: page.searchIndex >= 0 && page.searchIndex < page.searchHits.length - 1
                    onClicked: page.nextHit(true)
                }
                QQC2.ToolButton {
                    implicitWidth: Style.touchTarget
                    implicitHeight: Style.touchTarget
                    icon.name: "go-down"
                    display: QQC2.AbstractButton.IconOnly
                    text: i18nc("@action:button", "Newer result")
                    enabled: page.searchIndex > 0
                    onClicked: page.nextHit(false)
                }
                QQC2.ToolButton {
                    implicitWidth: Style.touchTarget
                    implicitHeight: Style.touchTarget
                    icon.name: "dialog-close"
                    display: QQC2.AbstractButton.IconOnly
                    text: i18nc("@action:button", "Close search")
                    onClicked: page.closeSearch()
                }
            }
        }
    }

    title: displayTitle
    padding: 0
    Kirigami.ColumnView.fillWidth: true
    Kirigami.Theme.colorSet: Kirigami.Theme.View
    Kirigami.Theme.inherit: false

    function reloadThread() {
        thread = Sigmo.thread(threadId);
    }
    // Opening a group asks whether a call runs in it (thread.group_call follows); other chats are left alone.
    function peekGroupCall() {
        Sigmo.call.peek(threadId);
    }

    onThreadIdChanged: {
        if (composer.threadId === threadId)
            return;
        closeSearch();
        clearSelection();
        finishViewOnce();
        composer.storeDraft();
        reloadThread();
        peekGroupCall();
        composer.load(threadId, thread.draft || "");
        markReadTimer.restart();
    }
    Component.onCompleted: {
        settleTimer.restart();
        reloadThread();
        peekGroupCall();
        composer.load(threadId, thread.draft || "");
    }
    Component.onDestruction: {
        composer.storeDraft();
        finishViewOnce();
    }

    // The window keeps this page, hidden, after the chat was left (leave) and shows the next chat in it (enter).
    function leave() {
        closeSearch();
        clearSelection();
        closePopups();
        composer.storeDraft();
        // Ends typing, a reply or edit and a running voice recording; the draft stays.
        composer.load(threadId, composer.editing ? "" : composer.text);
        finishViewOnce();
    }
    function enter(thread) {
        if (thread !== threadId) {
            threadId = thread;
            return;
        }
        reloadThread();
        peekGroupCall();
        list.positionViewAtBeginning();
        settleTimer.restart();
        markReadTimer.restart();
    }

    function finishViewOnce() {
        for (const id of viewOnceOpened)
            Sigmo.openViewOnce(id);
        viewOnceOpened = [];
    }
    // Shows view-once media (a picture here, anything else in its application); afterwards it is gone.
    function openViewOnce(row) {
        const m = messages.get(row);
        const a = (m.attachments || [])[0];
        if (!a)
            return;
        if (a.state !== "ready" || !a.file) {
            if (a.state !== "loading")
                Sigmo.downloadAttachment(m.id, a.index);
            win.showConfirmation(i18nc("view-once media is downloading", "Loading…"));
            return;
        }
        if ((a.mime || "").startsWith("image/")) {
            const viewer = win.openLayer("pages/ImageViewerPage.qml", { source: a.file, viewOnce: true });
            if (viewer)
                viewer.closed.connect(() => Sigmo.openViewOnce(m.id));
        } else {
            Qt.openUrlExternally(Sigmo.fileUrl(a.file));
            viewOnceOpened = viewOnceOpened.concat([m.id]);
        }
    }

    Connections {
        target: Sigmo
        function onCoreEvent(type, payload) {
            if ((type === "thread_updated" || type === "group_updated") && payload.thread
                    && (payload.thread.id === page.threadId || payload.thread === page.threadId))
                page.reloadThread();
            // A chat started on a phone number moved to the account once the other side answered.
            if (type === "thread_removed" && payload.merged_into && payload.thread === page.threadId && page.visible) {
                const typed = composer.text;
                page.win.openThread(payload.merged_into);
                if (typed && !composer.text)
                    composer.load(page.threadId, typed);
            }
        }
        function onWindowActiveChanged() {
            markReadTimer.restart();
        }
        function onComposerFocusRequested(thread) {
            if (thread === page.threadId)
                Qt.callLater(composer.focusInput);
        }
    }

    // Read receipts go out when the newest messages are on screen in an active window.
    Timer {
        id: markReadTimer
        interval: 600
        onTriggered: {
            if (Sigmo.windowActive && page.visible && list.atNewest)
                messages.markRead();
        }
    }

    titleDelegate: RowLayout {
        Layout.fillWidth: true
        spacing: Kirigami.Units.smallSpacing

        // ---- while selecting: end the selection, how many, copy, delete
        QQC2.ToolButton {
            objectName: "endSelectionButton"
            visible: page.selecting
            implicitWidth: Style.touchTarget
            implicitHeight: Style.touchTarget
            icon.name: "dialog-close"
            display: QQC2.AbstractButton.IconOnly
            text: i18nc("@action:button", "End selection")
            QQC2.ToolTip.text: text
            QQC2.ToolTip.visible: hovered
            onClicked: page.clearSelection()
        }
        QQC2.Label {
            objectName: "selectionCount"
            visible: page.selecting
            Layout.fillWidth: true
            text: i18ncp("messages selected", "%1 selected", "%1 selected", page.selection.length)
            font.weight: Font.DemiBold
            elide: Text.ElideRight
        }
        QQC2.ToolButton {
            visible: page.selecting && page.selection.some(m => !m.deleted && (m.body || "").length > 0)
            implicitWidth: Style.touchTarget
            implicitHeight: Style.touchTarget
            icon.name: "edit-copy"
            display: QQC2.AbstractButton.IconOnly
            text: i18nc("@action:button", "Copy text")
            QQC2.ToolTip.text: text
            QQC2.ToolTip.visible: hovered
            onClicked: page.copySelection()
        }
        QQC2.ToolButton {
            objectName: "deleteSelectionButton"
            visible: page.selecting
            implicitWidth: Style.touchTarget
            implicitHeight: Style.touchTarget
            icon.name: "edit-delete"
            display: QQC2.AbstractButton.IconOnly
            text: i18nc("@action:button", "Delete")
            QQC2.ToolTip.text: text
            QQC2.ToolTip.visible: hovered
            onClicked: page.askDelete(page.selection)
        }

        // ---- otherwise: chat list, title, calls, search
        QQC2.ToolButton {
            implicitWidth: Style.touchTarget
            implicitHeight: Style.touchTarget
            visible: !page.selecting && page.win.twoColumns
            icon.name: page.win.listMode === "full" ? "sidebar-collapse-left" : "sidebar-expand-left"
            display: QQC2.AbstractButton.IconOnly
            text: page.win.listMode === "full" ? i18nc("@action:button", "Hide chat list") : i18nc("@action:button", "Show chat list")
            QQC2.ToolTip.text: text
            QQC2.ToolTip.visible: hovered
            onClicked: page.win.toggleList()
        }

        QQC2.AbstractButton {
            visible: !page.selecting
            Layout.fillWidth: true
            Layout.fillHeight: true
            onClicked: page.win.openDetails(page.threadId)
            Accessible.name: i18nc("@action:button", "Chat details")
            contentItem: RowLayout {
                spacing: Kirigami.Units.largeSpacing
                ThreadAvatar {
                    Layout.preferredWidth: Math.round(Kirigami.Units.gridUnit * 2)
                    Layout.preferredHeight: Layout.preferredWidth
                    key: page.threadId
                    path: page.thread.avatar || ""
                    name: page.displayTitle
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0
                    QQC2.Label {
                        Layout.fillWidth: true
                        text: page.displayTitle
                        font.weight: Font.DemiBold
                        elide: Text.ElideRight
                        maximumLineCount: 1
                    }
                    QQC2.Label {
                        Layout.fillWidth: true
                        visible: text.length > 0
                        elide: Text.ElideRight
                        maximumLineCount: 1
                        font.pointSize: Style.smallPt
                        color: messages.typingNames.length > 0 ? Style.accentText : Kirigami.Theme.disabledTextColor
                        text: {
                            const t = messages.typingNames;
                            if (t.length === 1)
                                return page.isGroup ? i18nc("%1 is a name", "%1 is typing…", t[0]) : i18n("typing…");
                            if (t.length > 1)
                                return i18n("%1 people are typing…", t.length);
                            const parts = [];
                            if (page.isGroup)
                                parts.push(i18np("%1 member", "%1 members", page.thread.member_count || 0));
                            else
                                parts.push(Sigmo.formatMuteUntil(page.thread.muted_until || 0));
                            if ((page.thread.expire_timer || 0) > 0)
                                parts.push("⏱ " + Sigmo.formatExpiry(page.thread.expire_timer));
                            return parts.filter(p => p.length > 0).join(" · ");
                        }
                    }
                }
            }
        }

        // Calls with the person of a one-to-one chat, or in the group (joining its running call); during a call they
        // lead back to it.
        Repeater {
            model: page.canCall && !page.selecting ? [false, true] : []
            delegate: QQC2.ToolButton {
                required property bool modelData
                objectName: modelData ? "videoCallButton" : "callButton"
                implicitWidth: Style.touchTarget
                implicitHeight: Style.touchTarget
                icon.name: modelData ? "camera-video" : "call-start"
                display: QQC2.AbstractButton.IconOnly
                text: page.groupCall ? (modelData ? i18nc("@action:button", "Join the call with video") : i18nc("@action:button", "Join the call"))
                    : page.isGroup ? (modelData ? i18nc("@action:button", "Group video call") : i18nc("@action:button", "Group call"))
                    : (modelData ? i18nc("@action:button", "Video call") : i18nc("@action:button", "Call"))
                QQC2.ToolTip.text: text
                QQC2.ToolTip.visible: hovered
                onClicked: Sigmo.call.active ? page.win.showCall() : Sigmo.call.start(page.threadId, modelData)
            }
        }

        QQC2.ToolButton {
            visible: !page.selecting
            implicitWidth: Style.touchTarget
            implicitHeight: Style.touchTarget
            icon.name: "search"
            display: QQC2.AbstractButton.IconOnly
            text: i18nc("@action:button", "Search in chat")
            QQC2.ToolTip.text: text
            QQC2.ToolTip.visible: hovered
            onClicked: page.searching ? page.closeSearch() : page.openSearch()
        }
    }

    MessageModel {
        id: messages
        thread: page.threadId
        onModelReset: {
            Qt.callLater(() => list.positionViewAtBeginning());
            settleTimer.restart();
        }
        // The one place that follows new messages: our own (whatever was sent: text, poll, sticker, voice note,
        // a scheduled one sent now, a reply) always brings the list to it, also when scrolled up or opened at an
        // old message; others' only while the newest is on screen. It stays there while the new row settles.
        onMessageAdded: outgoing => {
            if (outgoing || list.atNewest) {
                list.positionViewAtBeginning();
                settleTimer.restart();
            }
            markReadTimer.restart();
        }
    }

    // Images load asynchronously and change heights; stay at the newest message meanwhile.
    Timer {
        id: settleTimer
        interval: 250
        repeat: true
        property int runs: 0
        onRunningChanged: if (running) runs = 0
        onTriggered: {
            list.positionViewAtBeginning();
            if (++runs >= 4)
                stop();
        }
    }

    // ---- messages
    ListView {
        id: list
        objectName: "messageList"
        anchors.fill: parent
        model: messages
        verticalLayoutDirection: ListView.BottomToTop
        clip: true
        cacheBuffer: Kirigami.Units.gridUnit * 30
        boundsBehavior: Flickable.StopAtBounds
        topMargin: Kirigami.Units.largeSpacing
        QQC2.ScrollBar.vertical: QQC2.ScrollBar {}
        // True while the newest message is (nearly) on screen.
        property bool atNewest: true
        function updateAtNewest() {
            const it = itemAtIndex(0);
            atNewest = count === 0 || (it !== null && it.y + it.height <= contentY + height + Kirigami.Units.gridUnit * 2);
        }
        onContentYChanged: updateAtNewest()
        onCountChanged: Qt.callLater(updateAtNewest)
        // Whether the list stays with the newest message when its size changes: set when the newest is reached,
        // cleared when the user scrolls away or a search hit is shown. A smaller view (the keyboard opens, e.g. when
        // a dialog gives the focus back to the input field) would otherwise cut the newest message off.
        property bool followNewest: true
        onMovementEnded: followNewest = atNewest
        onHeightChanged: {
            if (followNewest)
                positionViewAtBeginning();
            Qt.callLater(updateAtNewest);
        }
        onAtNewestChanged: {
            if (atNewest) {
                followNewest = true;
                markReadTimer.restart();
            }
        }
        // Older messages are loaded when the top is reached.
        onAtYBeginningChanged: if (atYBeginning && messages.hasOlder && count > 0) Qt.callLater(messages.loadOlder)

        readonly property real bubbleMax: Math.min(width * (page.win.wide ? 0.66 : 0.8), Kirigami.Units.gridUnit * 30)

        delegate: MessageDelegate {
            isGroup: page.isGroup
            canCall: page.canCall
            runningCallId: page.groupCall && !page.groupCall.joined ? page.groupCall.call_id : ""
            maxBubbleWidth: list.bubbleMax
            selected: page.searchIndex >= 0 && page.searchIndex < page.searchHits.length && page.searchHits[page.searchIndex].id === messageId
            selecting: page.selecting
            checked: page.selecting && page.selection.some(m => m.id === messageId)
            highlightText: page.searchQuery
            onTapped: page.selecting ? page.toggleSelected(index) : page.openMenu(index)
            onHeld: page.toggleSelected(index)
            onReactionsTapped: page.openMenu(index, true)
            onReply: if (page.canWrite) composer.startReply(messages.get(index))
            onAuthorClicked: page.win.openPerson(author, page.threadId)
            onQuoteClicked: (author, ts) => page.jumpTo(author, ts)
            onImageClicked: path => page.win.openLayer("pages/ImageViewerPage.qml", { source: path })
            onAttachmentClicked: i => {
                const m = messages.get(index);
                const a = m.attachments[i];
                if (a.state === "ready" && a.file)
                    Qt.openUrlExternally(Sigmo.fileUrl(a.file));
                else if (a.state !== "loading")
                    Sigmo.downloadAttachment(m.id, i);
            }
            onMentionClicked: aci => page.win.openPerson(aci, page.isGroup ? page.threadId : "")
            onViewOnceClicked: page.openViewOnce(index)
            onPollVote: options => {
                const m = messages.get(index);
                Sigmo.votePoll(page.threadId, m.author, m.ts, options);
            }
            onPollEnd: Sigmo.endPoll(page.threadId, messages.get(index).ts)
            onCallBack: video => Sigmo.call.start(page.threadId, video)
        }

        // Typing bubble sits below the newest message.
        header: Item {
            width: ListView.view.width
            // The gap below the newest message is part of the list: positionViewAtBeginning() leaves margins out.
            height: Kirigami.Units.smallSpacing + (messages.typingNames.length > 0 ? typingBubble.height + Kirigami.Units.smallSpacing : 0)
            Rectangle {
                id: typingBubble
                visible: messages.typingNames.length > 0
                anchors.left: parent.left
                anchors.leftMargin: Kirigami.Units.largeSpacing
                anchors.bottom: parent.bottom
                anchors.bottomMargin: Kirigami.Units.smallSpacing
                width: dots.width + Kirigami.Units.largeSpacing * 3
                height: Math.round(Kirigami.Units.gridUnit * 2)
                radius: Style.bubbleRadius
                color: Style.incomingBubble(Kirigami.Theme)
                TypingDots {
                    id: dots
                    anchors.centerIn: parent
                    running: parent.visible && messages.typingNames.length > 0
                }
            }
        }

        Kirigami.PlaceholderMessage {
            anchors.centerIn: parent
            width: parent.width - Kirigami.Units.gridUnit * 4
            visible: list.count === 0
            icon.name: page.isSelf ? "document-edit" : "dialog-messages"
            text: page.isSelf ? i18n("Notes to yourself") : i18n("No messages yet")
            explanation: page.isSelf ? i18n("Messages here are synced to your linked devices.") : i18n("Say hello!")
        }
    }

    // jump to newest
    QQC2.RoundButton {
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        anchors.margins: Kirigami.Units.largeSpacing
        visible: !list.atNewest && list.count > 0
        icon.name: "go-down"
        implicitWidth: Style.touchTarget
        implicitHeight: Style.touchTarget
        text: i18nc("@action:button", "Jump to newest")
        display: QQC2.AbstractButton.IconOnly
        onClicked: list.positionViewAtBeginning()
        UnreadBadge {
            anchors.horizontalCenter: parent.horizontalCenter
            anchors.bottom: parent.top
            anchors.bottomMargin: -Kirigami.Units.smallSpacing
            count: page.thread.unread || 0
        }
    }

    // Swipe in from the left edge to bring the list back (wide mode).
    DragHandler {
        id: edgeSwipe
        enabled: page.win.twoColumns && page.win.listMode !== "full"
        target: null
        xAxis.enabled: true
        yAxis.enabled: false
        dragThreshold: Kirigami.Units.gridUnit
        property bool fromEdge: false
        onActiveChanged: {
            if (active) {
                fromEdge = centroid.pressPosition.x < Kirigami.Units.gridUnit * 1.5;
                return;
            }
            if (fromEdge && activeTranslation.x > Kirigami.Units.gridUnit * 3)
                page.win.listMode = page.win.listMode === "hidden" && activeTranslation.x < Kirigami.Units.gridUnit * 8 ? "rail" : "full";
            fromEdge = false;
        }
    }

    footer: ColumnLayout {
        spacing: 0
        ScheduledBar {
            id: scheduledBar
            Layout.fillWidth: true
            threadId: page.threadId
        }
        Composer {
            id: composer
            Layout.fillWidth: true
            visible: page.canWrite
        }
        QQC2.ToolBar {
            Layout.fillWidth: true
            visible: !page.canWrite
            position: QQC2.ToolBar.Footer
            contentItem: ColumnLayout {
                QQC2.Label {
                    Layout.fillWidth: true
                    Layout.margins: Kirigami.Units.largeSpacing
                    horizontalAlignment: Text.AlignHCenter
                    wrapMode: Text.Wrap
                    text: !Sigmo.registered ? i18n("This device is no longer linked to your Signal account. You can read this chat, but not send messages.")
                          : page.thread.requested ? i18n("You asked to join this group. You can read and write here once an admin approves your request.")
                          : page.thread.left ? i18n("You are no longer a member of this group.")
                          : i18n("You blocked this chat. You will not receive messages until you unblock it.")
                }
                QQC2.Button {
                    visible: !Sigmo.registered
                    Layout.alignment: Qt.AlignHCenter
                    Layout.bottomMargin: Kirigami.Units.largeSpacing
                    icon.name: Sigmo.primaryDevice ? "contact-new" : "phone"
                    text: Sigmo.primaryDevice ? i18nc("@action:button", "Register again") : i18nc("@action:button", "Link again")
                    onClicked: page.win.setUpAgain(Sigmo.primaryDevice ? "register" : "link")
                }
                QQC2.Button {
                    visible: Sigmo.registered && !!page.thread.requested
                    Layout.alignment: Qt.AlignHCenter
                    Layout.bottomMargin: Kirigami.Units.largeSpacing
                    enabled: !cancelRequest.busy
                    text: i18nc("@action:button", "Withdraw request")
                    onClicked: cancelRequest.run(Sigmo.cancelJoinRequest(page.threadId))
                    PendingCommand {
                        id: cancelRequest
                        onSucceeded: data => {
                            if (data.state === "cancelled")
                                page.win.closeThread();
                        }
                    }
                }
                QQC2.Button {
                    visible: Sigmo.registered && !!page.thread.blocked
                    Layout.alignment: Qt.AlignHCenter
                    Layout.bottomMargin: Kirigami.Units.largeSpacing
                    text: i18nc("@action:button", "Unblock")
                    onClicked: Sigmo.setBlocked(page.threadId, false)
                }
            }
        }
    }

    // ---- message menu
    // Over the message; onReactions: opened on its reactions, showing who reacted.
    function openMenu(row, onReactions) {
        const item = list.itemAtIndex(row);
        if (!item)
            return;
        menuMessage = messages.get(row);
        messageMenu.load().openFor(item, menuMessage, !!onReactions);
    }

    function jumpTo(author, ts, silent) {
        const row = messages.findMessage(author, ts);
        if (row < 0) {
            if (!silent)
                win.showPassiveNotification(i18n("The original message is no longer available."));
            return;
        }
        list.followNewest = false;
        list.positionViewAtIndex(row, ListView.Center);
        const item = list.itemAtIndex(row);
        if (item)
            item.flash();
    }

    function reactWith(emoji) {
        const m = menuMessage;
        if (!m)
            return;
        const mine = (m.reactions || []).find(r => r.mine);
        Sigmo.react(threadId, m.author, m.ts, emoji, mine !== undefined && mine.emoji === emoji);
        win.addRecentEmoji(emoji);
    }

    function closePopups() {
        previewTimer.stop();
        messageMenu.close();
        emojiPicker.close();
        infoDialog.close();
        deleteDialog.close();
    }

    // Preview tool: the menu on the newest message with text that is not outgoing; withPicker: the emoji picker
    // instead. which: "newest", "oldest" (the topmost on screen) or "middle" of the messages on screen with a menu.
    function previewMenu(withPicker, which) {
        return previewLater(() => showPreviewMenu(withPicker, which));
    }
    // The preview states come right after the chat opened, before the list has its rows.
    function previewLater(fn) {
        previewTimer.fn = fn;
        previewTimer.restart();
        return messages.count > 0;
    }
    Timer {
        id: previewTimer
        property var fn: null
        interval: 400
        onTriggered: if (fn) fn()
    }
    function showPreviewMenu(withPicker, which) {
        const rows = [];
        for (let i = 0; i < messages.count; ++i) {
            const item = list.itemAtIndex(i);
            if (!item || !item.actionable)
                continue;
            const y = item.mapToItem(list, 0, 0).y;
            if (y + item.height > 0 && y < list.height)
                rows.push(i);
        }
        if (rows.length === 0)
            return false;
        let row = rows[0];
        if (which === "oldest")
            row = rows[rows.length - 1];
        else if (which === "middle")
            row = rows[Math.floor(rows.length / 2)];
        else if (!which) {
            const textRow = rows.find(i => {
                const m = messages.get(i);
                return !m.outgoing && m.body && m.kind === "text" && !m.deleted;
            });
            row = textRow !== undefined ? textRow : row;
        }
        openMenu(row);
        if (withPicker) {
            messageMenu.close();
            emojiPicker.open();
        }
        return true;
    }

    // Preview tool: who reacted to the newest message on screen with reactions.
    function previewReactions() {
        return previewLater(showPreviewReactions);
    }
    function showPreviewReactions() {
        for (let i = 0; i < messages.count; ++i) {
            if ((messages.get(i).reactions || []).length > 0) {
                settleTimer.stop();
                list.followNewest = false;
                list.positionViewAtIndex(i, ListView.Center);
                previewLater(() => openMenu(i, true));
                return;
            }
        }
    }
    // Preview tool: the two newest messages with a menu selected.
    function previewSelect() {
        return previewLater(showPreviewSelect);
    }
    function showPreviewSelect() {
        clearSelection();
        for (let i = 0; i < messages.count && selection.length < 2; ++i) {
            const item = list.itemAtIndex(i);
            if (item && item.actionable)
                toggleSelected(i);
        }
        return selection.length > 0;
    }

    LazyPopup {
        id: messageMenu
        objectName: "messageMenu"
        readonly property var m: page.menuMessage || ({})
        sourceComponent: MessageFocus {
            canReact: page.canWrite && messageMenu.m.kind !== "story" && !messageMenu.m.deleted
            onReact: emoji => page.reactWith(emoji)
            onMoreReactions: emojiPicker.open()
            onPersonClicked: aci => page.win.openPerson(aci, page.isGroup ? page.threadId : "")
            actions: [
                Kirigami.Action {
                    icon.name: "mail-reply-sender"
                    text: i18nc("@action", "Reply")
                    visible: page.canWrite && messageMenu.m.kind !== "story" && !messageMenu.m.deleted
                    onTriggered: composer.startReply(page.menuMessage)
                },
                Kirigami.Action {
                    icon.name: "document-edit"
                    text: i18nc("@action", "Edit")
                    visible: {
                        const m = messageMenu.m;
                        return page.canWrite && !!m.outgoing && !m.deleted && m.kind === "text" && Sigmo.now() - (m.ts || 0) < Style.changeWindowMs
                               && (m.body || "").length > 0 && !m.poll && !m.view_once;
                    }
                    onTriggered: composer.startEdit(page.menuMessage)
                },
                Kirigami.Action {
                    icon.name: "edit-copy"
                    text: i18nc("@action", "Copy text")
                    visible: (messageMenu.m.body || "").length > 0 && !messageMenu.m.deleted
                    onTriggered: {
                        Sigmo.copyToClipboard(page.menuMessage.body);
                        page.win.showConfirmation(i18n("Copied"));
                    }
                },
                Kirigami.Action {
                    icon.name: "list-add"
                    text: i18nc("@action", "Add sticker pack")
                    visible: Sigmo.registered && !messageMenu.m.outgoing && (messageMenu.m.attachments || []).some(a => a.sticker && a.pack_id)
                    onTriggered: {
                        const a = page.menuMessage.attachments.find(x => x.sticker && x.pack_id);
                        stickerInstall.run(Sigmo.installStickerPack(page.menuMessage.id, a.index));
                    }
                },
                Kirigami.Action {
                    icon.name: "documentinfo"
                    text: i18nc("@action", "Info")
                    onTriggered: infoDialog.open()
                },
                Kirigami.Action {
                    icon.name: "edit-delete"
                    icon.color: Kirigami.Theme.negativeTextColor
                    text: i18nc("@action", "Delete")
                    onTriggered: page.askDelete([page.menuMessage])
                }
            ]
        }
    }

    PendingCommand {
        id: stickerInstall
        onSucceeded: data => page.win.showPassiveNotification(data.already ? i18n("You already have this sticker pack.")
                                                                           : i18n("Sticker pack added."))
    }

    LazyPopup {
        id: emojiPicker
        sourceComponent: EmojiPicker {
                recent: page.win.uiSettings.recentEmojis || []
                onPicked: emoji => page.reactWith(emoji)
        }
    }

    // Deleting one or more messages: for me always; for everyone only where all are our own and recent enough.
    LazyPopup {
        id: deleteDialog
        objectName: "deleteDialog"
        sourceComponent: Kirigami.PromptDialog {
            property var targets: []
            readonly property bool forEveryone: Sigmo.registered && targets.length > 0
                && targets.every(m => m.outgoing && !m.deleted && Sigmo.now() - (m.ts || 0) < Style.changeWindowMs)
            title: i18ncp("@title:dialog", "Delete message?", "Delete %1 messages?", targets.length)
            subtitle: forEveryone ? i18n("Deleting for everyone removes it for all recipients who use an up-to-date Signal app.")
                                  : i18n("Only your own messages of the last 24 hours can be deleted for everyone.")
            standardButtons: Kirigami.Dialog.Cancel
            function remove(everyone) {
                for (const m of targets)
                    Sigmo.deleteMessage(page.threadId, m.author, m.ts, everyone);
                page.clearSelection();
                close();
            }
            customFooterActions: [
                Kirigami.Action {
                    objectName: "deleteForEveryone"
                    text: i18nc("@action", "Delete for everyone")
                    icon.name: "edit-delete"
                    visible: deleteDialog.item ? deleteDialog.item.forEveryone : false
                    onTriggered: deleteDialog.item.remove(true)
                },
                Kirigami.Action {
                    objectName: "deleteForMe"
                    text: i18nc("@action", "Delete for me")
                    icon.name: "edit-delete"
                    onTriggered: deleteDialog.item.remove(false)
                }
            ]
        }
    }

    LazyPopup {
        id: infoDialog
        readonly property var m: page.menuMessage || ({})
        sourceComponent: Kirigami.Dialog {
            title: i18nc("@title:dialog", "Message details")
            standardButtons: Kirigami.Dialog.Close
            preferredWidth: Kirigami.Units.gridUnit * 20
            padding: Kirigami.Units.largeSpacing
            contentItem: Kirigami.FormLayout {
                QQC2.Label {
                    Kirigami.FormData.label: infoDialog.m.outgoing ? i18n("Sent:") : i18n("From:")
                    text: infoDialog.m.outgoing ? Sigmo.formatDateTime(infoDialog.m.ts || 0) : (infoDialog.m.author_name || "")
                }
                QQC2.Label {
                    visible: !infoDialog.m.outgoing
                    Kirigami.FormData.label: i18n("Sent:")
                    text: Sigmo.formatDateTime(infoDialog.m.ts || 0)
                }
                QQC2.Label {
                    visible: !infoDialog.m.outgoing && (infoDialog.m.ts_server || 0) > 0
                    Kirigami.FormData.label: i18n("Received:")
                    text: Sigmo.formatDateTime(infoDialog.m.ts_server || 0)
                }
                QQC2.Label {
                    visible: !!infoDialog.m.outgoing
                    Kirigami.FormData.label: i18n("Status:")
                    text: ({ pending: i18n("Sending"), sent: i18n("Sent"), delivered: i18n("Delivered"), read: i18n("Read"),
                             failed: i18n("Not sent") })[infoDialog.m.status] || ""
                }
                QQC2.Label {
                    visible: !!infoDialog.m.edited
                    Kirigami.FormData.label: i18n("Edited:")
                    text: i18n("Yes")
                }
        }
    }
    }
}

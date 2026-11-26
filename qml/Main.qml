// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtCore as Core
import org.kde.kirigami as Kirigami
import org.sigmo.models

Kirigami.ApplicationWindow {
    id: root

    title: i18nc("@title:window", "Sigmo")
    width: Kirigami.Units.gridUnit * 24
    height: Kirigami.Units.gridUnit * 42
    minimumWidth: Kirigami.Units.gridUnit * 14
    minimumHeight: Kirigami.Units.gridUnit * 18

    // Two columns (list + chat) from this width on.
    readonly property bool wide: width >= Kirigami.Units.gridUnit * 38
    // Width of the list column in wide mode: "full" list, avatar "rail" or "hidden".
    property string listMode: "full"
    readonly property real railWidth: Kirigami.Units.gridUnit * 4
    readonly property real listWidth: Math.round(Math.min(Kirigami.Units.gridUnit * 21, width * 0.4))
    readonly property string currentThread: Sigmo.activeThread

    property Kirigami.Page chatListPage
    property Kirigami.Page chatPage

    Core.Settings {
        id: uiSettings
        category: "ui"
        // Where the list goes when a chat is opened in wide mode: "rail", "hidden" or "full" (stay open).
        property string collapseTo: "rail"
        property var recentEmojis: []
    }
    property alias uiSettings: uiSettings

    pageStack.globalToolBar.style: Kirigami.ApplicationHeaderStyle.ToolBar
    readonly property bool twoColumns: wide && Sigmo.registered
    pageStack.globalToolBar.showNavigationButtons: twoColumns ? Kirigami.ApplicationHeaderStyle.NoNavigationButtons
                                                              : Kirigami.ApplicationHeaderStyle.ShowBackButton
    pageStack.columnView.columnResizeMode: twoColumns ? Kirigami.ColumnView.FixedColumns : Kirigami.ColumnView.SingleColumn
    // In two-column mode only the list column uses this width; the chat fills the rest.
    pageStack.defaultColumnWidth: chatListPage && twoColumns ? Math.max(1, chatListPage.columnWidth) : listWidth
    pageStack.interactive: !twoColumns

    onWideChanged: if (!wide && Sigmo.registered && pageStack.depth > 1) pageStack.currentIndex = pageStack.depth - 1

    Component.onCompleted: resetStack()
    onActiveChanged: Sigmo.windowActive = active && visible
    onVisibleChanged: Sigmo.windowActive = active && visible

    Connections {
        target: Sigmo
        property bool wasRegistered: Sigmo.registered
        function onAccountChanged() {
            if (wasRegistered !== Sigmo.registered) {
                wasRegistered = Sigmo.registered;
                root.resetStack();
            }
        }
        function onOpenThreadRequested(thread) {
            if (!root.visible)
                root.show();
            root.requestActivate();
            root.openThread(thread);
        }
        function onCallIncoming(thread, video) {
            callDialog.thread = thread;
            callDialog.video = video;
            callDialog.open();
        }
        function onErrorOccurred(scope, message) {
            root.showPassiveNotification(message, "long");
        }
    }

    // Pages are created here with an Item parent and then pushed; pushing URLs makes Kirigami create them
    // under a QtObject, which Qt reports as "not placed in the graphics scene".
    Item {
        id: pageHolder
        visible: false
    }
    property var ownedLayers: []

    function createPage(file, props) {
        const component = Qt.createComponent(Qt.resolvedUrl(file));
        if (component.status !== Component.Ready) {
            console.warn(component.errorString());
            return null;
        }
        return component.createObject(pageHolder, props || {});
    }

    function pushPage(file, props) {
        const page = createPage(file, props);
        return page ? pageStack.push(page) : null;
    }

    pageStack.onPageRemoved: page => {
        if (page && page.parent === pageHolder)
            page.destroy();
    }

    Connections {
        target: root.pageStack.layers
        function onDepthChanged() {
            Qt.callLater(root.cleanupLayers);
        }
    }

    function cleanupLayers() {
        const alive = [];
        for (const page of ownedLayers) {
            if (!page)
                continue;
            if (pageStack.layers.find(p => p === page))
                alive.push(page);
            else
                page.destroy();
        }
        ownedLayers = alive;
    }

    function resetStack() {
        pageStack.layers.clear();
        pageStack.clear();
        chatPage = null;
        Sigmo.activeThread = "";
        listMode = "full";
        if (Sigmo.registered) {
            chatListPage = pushPage("pages/ChatListPage.qml");
        } else {
            chatListPage = null;
            pushPage("pages/WelcomePage.qml");
        }
    }

    function openThread(thread) {
        if (!Sigmo.registered || !thread)
            return;
        pageStack.layers.clear();
        Sigmo.activeThread = thread;
        if (pageStack.depth < 2 || pageStack.get(1) !== chatPage) {
            while (pageStack.depth > 1)
                pageStack.pop();
            chatPage = pushPage("pages/ChatPage.qml", { threadId: thread });
        } else {
            chatPage.threadId = thread;
            pageStack.currentIndex = 1;
        }
        const autoCollapse = Sigmo.settings && Sigmo.settings.autoCollapseWindow !== undefined ? Sigmo.settings.autoCollapseWindow : true;
        if (twoColumns && listMode === "full" && autoCollapse)
            listMode = uiSettings.collapseTo;
    }

    function closeThread() {
        pageStack.layers.clear();
        Sigmo.activeThread = "";
        while (pageStack.depth > 1)
            pageStack.pop();
        chatPage = null;
        listMode = "full";
    }

    function openDetails(thread) {
        return openLayer("pages/ChatDetailsPage.qml", { threadId: thread });
    }

    // Full-window pages (settings, profile, new chat, ...).
    function openLayer(file, props) {
        const page = createPage(file, props);
        if (!page)
            return null;
        ownedLayers = ownedLayers.concat([page]);
        return pageStack.layers.push(page);
    }

    function toggleList() {
        listMode = listMode === "full" ? (uiSettings.collapseTo === "full" ? "rail" : uiSettings.collapseTo) : "full";
    }

    function addRecentEmoji(emoji) {
        let list = (uiSettings.recentEmojis || []).filter(e => e !== emoji);
        list.unshift(emoji);
        uiSettings.recentEmojis = list.slice(0, 24);
    }

    Kirigami.PromptDialog {
        id: callDialog
        property string thread
        property bool video
        title: video ? i18nc("@title:dialog", "Incoming video call") : i18nc("@title:dialog", "Incoming call")
        subtitle: i18n("%1 is calling. Calls are not supported in Sigmo yet, they will come in a later version. Please answer on another device.",
                       Sigmo.thread(thread).title || "")
        standardButtons: Kirigami.Dialog.Ok
    }

    // ---- Preview hooks for the screenshot tool (tests/ui). Not used by the app.
    function preview(state, arg) {
        if (chatPage)
            chatPage.closePopups();
        callDialog.close();
        pageStack.layers.clear();
        if (!Sigmo.registered)
            resetStack();
        if (Sigmo.registered) {
            if (pageStack.depth > 1 && state !== "chat" && state !== "menu" && state !== "details" && state !== "reactions")
                closeThread();
        }
        switch (state) {
        case "chatlist":
            listMode = "full";
            return true;
        case "chat":
            openThread(arg);
            return true;
        case "chat-list-open":
            openThread(arg);
            listMode = "full";
            return true;
        case "menu":
            openThread(arg);
            return chatPage ? chatPage.previewMenu(false) : false;
        case "reactions":
            openThread(arg);
            return chatPage ? chatPage.previewMenu(true) : false;
        case "details":
            openThread(arg);
            openDetails(arg);
            return true;
        case "profile":
            openLayer("pages/ProfilePage.qml");
            return true;
        case "settings":
            openLayer("pages/SettingsPage.qml");
            return true;
        case "newchat":
            // arg: text for the search field, or "end" to scroll to the end of the list
            openLayer("pages/NewChatPage.qml", arg && arg !== "end" ? { initialQuery: arg } : {});
            if (arg === "end" && pageStack.layers.currentItem)
                pageStack.layers.currentItem.flickable.contentY = Math.max(0, pageStack.layers.currentItem.flickable.contentHeight - pageStack.layers.currentItem.flickable.height);
            return true;
        case "newgroup":
            openLayer("pages/NewGroupPage.qml");
            return true;
        case "devices":
            openLayer("pages/LinkedDevicesPage.qml");
            return true;
        case "calls":
            if (chatListPage)
                chatListPage.showCalls = true;
            return true;
        case "archive":
            if (chatListPage)
                chatListPage.showArchive = true;
            return true;
        case "safety":
            openLayer("pages/SafetyNumberPage.qml", { aci: Sigmo.aciOfThread(arg) });
            return true;
        case "incoming-call":
            callDialog.thread = arg;
            callDialog.open();
            return true;
        case "welcome":
        case "register":
        case "link":
            if (pageStack.currentItem && pageStack.currentItem.previewStep)
                return pageStack.currentItem.previewStep(state, arg);
            return false;
        }
        return false;
    }
}

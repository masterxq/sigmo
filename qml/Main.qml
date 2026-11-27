// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import QtCore as Core
import org.kde.kirigami as Kirigami
import org.sigmo.models

Kirigami.ApplicationWindow {
    id: root

    title: i18nc("@title:window", "Sigmo")
    // Shown by the application (after it applied the activation token), not while loading.
    visible: false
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
        location: Sigmo.uiSettingsLocation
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

    onActiveChanged: Sigmo.windowActive = active && visible
    onVisibleChanged: Sigmo.windowActive = active && visible

    Connections {
        target: Sigmo
        // Compare against what the stack shows, not against a property bound to Sigmo.registered: such a
        // binding may already be updated when this handler runs, and the change would be missed.
        function onAccountChanged() {
            if ((root.chatListPage !== null) !== Sigmo.registered)
                root.resetStack();
        }
        function onOpenThreadRequested(thread) {
            if (!root.visible)
                root.show();
            root.requestActivate();
            root.openThread(thread);
        }
        // Calls are not supported; a short hint instead of a dialog that interrupts whatever the user does.
        function onCallIncoming(thread, video) {
            root.showPassiveNotification(i18n("%1 is calling. Calls are not supported in Sigmo yet, please answer on another device.",
                                              Sigmo.thread(thread).title || ""), "long");
        }
        function onErrorOccurred(scope, message) {
            // Database and wallet errors get their own dialogs (Sigmo.databaseError, Sigmo.keyError).
            if (scope !== "database" && scope !== "keychain")
                root.showPassiveNotification(message, "long");
        }
        function onKeyErrorChanged() {
            if (Sigmo.keyError.length > 0)
                keyDialog.open();
            else
                keyDialog.close();
        }
        function onDatabaseErrorChanged() {
            if (Sigmo.databaseError.length > 0)
                databaseDialog.open();
            else
                databaseDialog.close();
        }
        function onSendCaptchaChanged() {
            if (Sigmo.sendCaptchaToken.length > 0)
                root.openCaptchaDialog();
            else
                captchaDialog.close();
        }
        function onCaptchaSubmitted(ok, error) {
            captchaDialog.busy = false;
            if (!ok)
                captchaDialog.error = error.startsWith("captcha rejected") ? i18n("The verification was not accepted. Please try again.")
                                                                           : error;
        }
    }
    Component.onCompleted: {
        resetStack();
        if (Sigmo.databaseError.length > 0)
            databaseDialog.open();
        if (Sigmo.keyError.length > 0)
            keyDialog.open();
        if (Sigmo.sendCaptchaToken.length > 0)
            openCaptchaDialog();
    }

    function openCaptchaDialog() {
        captchaDialog.error = "";
        captchaDialog.busy = false;
        captchaField.text = "";
        captchaDialog.open();
    }

    // The message database could not be opened; offer to start over (old data is kept by the app).
    Kirigami.PromptDialog {
        id: databaseDialog
        title: i18nc("@title:dialog", "Messages cannot be opened")
        subtitle: i18n("Sigmo could not open its data: %1\n\nYou can start over. The old data is kept as a backup and is not deleted. Afterwards this device has to be linked or registered again.",
                       Sigmo.databaseError)
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Start over")
                icon.name: "edit-reset"
                onTriggered: {
                    databaseDialog.close();
                    Sigmo.requestDataReset();
                }
            }
        ]
    }

    // The key of the message database could not be read from the wallet (locked, prompt cancelled or not
    // answered). The data is intact; only trying again is offered, never starting over.
    Kirigami.PromptDialog {
        id: keyDialog
        title: i18nc("@title:dialog", "Wallet not available")
        subtitle: i18n("Sigmo could not get the key for your messages from the wallet. The wallet may be locked, or the request was cancelled or not answered. Your messages are not affected.\n\nUnlock the wallet and try again.\n\nDetails: %1",
                       Sigmo.keyError)
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Try Again")
                icon.name: "view-refresh"
                onTriggered: {
                    keyDialog.close();
                    Sigmo.retryKey();
                }
            }
        ]
    }

    // Signal asks for a captcha before it accepts more messages.
    Kirigami.Dialog {
        id: captchaDialog
        property string error
        property bool busy: false
        title: i18nc("@title:dialog", "Verification needed")
        padding: Kirigami.Units.largeSpacing
        preferredWidth: Math.min(root.width - Kirigami.Units.gridUnit * 2, Kirigami.Units.gridUnit * 24)
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Send")
                icon.name: "dialog-ok"
                enabled: captchaField.text.trim().length > 0 && !captchaDialog.busy
                onTriggered: {
                    captchaDialog.error = "";
                    captchaDialog.busy = true;
                    Sigmo.submitCaptcha(captchaField.text);
                }
            }
        ]
        ColumnLayout {
            spacing: Kirigami.Units.largeSpacing
            QQC2.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: i18n("Signal holds your messages until you solve a short check. Open the check in the browser; when it is done, the browser opens Sigmo or shows a link starting with \"signalcaptcha://\". Paste that link here if Sigmo did not continue by itself.")
            }
            QQC2.Button {
                Layout.alignment: Qt.AlignHCenter
                icon.name: "internet-web-browser"
                text: i18nc("@action:button", "Open check in browser")
                onClicked: Qt.openUrlExternally(Sigmo.sendCaptchaUrl)
            }
            QQC2.TextField {
                id: captchaField
                Layout.fillWidth: true
                placeholderText: "signalcaptcha://…"
                inputMethodHints: Qt.ImhNoPredictiveText | Qt.ImhUrlCharactersOnly
            }
            Kirigami.InlineMessage {
                Layout.fillWidth: true
                visible: captchaDialog.error.length > 0
                type: Kirigami.MessageType.Error
                text: captchaDialog.error
            }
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

    // Asks before the history of a chat is deleted on this device; closes the chat if it is open.
    function confirmDeleteThread(thread) {
        deleteThreadDialog.thread = thread;
        deleteThreadDialog.open();
    }

    Kirigami.PromptDialog {
        id: deleteThreadDialog
        property string thread
        title: i18nc("@title:dialog", "Delete chat?")
        subtitle: i18n("All messages of this chat will be deleted from this device. Your other devices keep them.")
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Delete")
                icon.name: "edit-delete"
                onTriggered: {
                    deleteThreadDialog.close();
                    if (Sigmo.activeThread === deleteThreadDialog.thread)
                        root.closeThread();
                    Sigmo.deleteThread(deleteThreadDialog.thread);
                }
            }
        ]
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

    // ---- Preview hooks for the screenshot tool (tests/ui), which sets previewHooks on a window over MockCore. Off
    // in the app: some states run real commands (registration, linking).
    property bool previewHooks: false
    function preview(state, arg) {
        if (!previewHooks)
            return false;
        if (chatPage)
            chatPage.closePopups();
        captchaDialog.close();
        databaseDialog.close();
        keyDialog.close();
        pageStack.layers.clear();
        if (!Sigmo.registered)
            resetStack();
        if (Sigmo.registered) {
            if (pageStack.depth > 1 && state !== "chat" && state !== "menu" && state !== "details" && state !== "reactions" && state !== "search")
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
        case "members":
            openLayer("pages/GroupMembersPage.qml", { threadId: arg });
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
        case "archive":
            if (chatListPage)
                chatListPage.showArchive = true;
            return true;
        case "safety":
            openLayer("pages/SafetyNumberPage.qml", { aci: Sigmo.aciOfThread(arg) });
            return true;
        case "search":
            openThread(arg);
            return chatPage ? chatPage.previewSearch("Treffpunkt") : false;
        case "captcha":
            openCaptchaDialog();
            return true;
        case "dberror":
            databaseDialog.open();
            return true;
        case "keyerror":
            keyDialog.open();
            return true;
        case "incoming-call":
            Sigmo.callIncoming(arg, false);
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

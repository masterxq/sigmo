// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import QtCore as Core
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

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
    // One column: the page of the chat that was left with Back, hidden behind the list and used for the next chat.
    property Kirigami.Page spareChatPage
    // A chat page built in the background once the chat list is shown, so that the first chat opens fast as well.
    property Kirigami.Page readyChatPage
    property var chatIncubator: null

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
    // Kirigami sizes its page headers for Breeze desktop buttons (40 px); ours are finger-sized (avatar and buttons
    // in the chat header), so every page header is as tall as the chat list's own one.
    pageStack.globalToolBar.preferredHeight: Style.headerHeight
                                             + (pageStack.globalToolBar.safeArea ? pageStack.globalToolBar.safeArea.margins.top : 0)
    readonly property bool twoColumns: wide && Sigmo.hasAccount
    pageStack.globalToolBar.showNavigationButtons: twoColumns ? Kirigami.ApplicationHeaderStyle.NoNavigationButtons
                                                              : Kirigami.ApplicationHeaderStyle.ShowBackButton
    pageStack.columnView.columnResizeMode: twoColumns ? Kirigami.ColumnView.FixedColumns : Kirigami.ColumnView.SingleColumn
    // In two-column mode only the list column uses this width; the chat fills the rest.
    pageStack.defaultColumnWidth: chatListPage && twoColumns ? Math.max(1, chatListPage.columnWidth) : listWidth
    // No swipe forward to a chat that was left.
    pageStack.interactive: !twoColumns && !spareChatPage

    onWideChanged: if (!wide && Sigmo.hasAccount && pageStack.depth > 1 && !spareChatPage) pageStack.currentIndex = pageStack.depth - 1
    // Two columns would show the hidden page.
    onTwoColumnsChanged: {
        if (twoColumns && spareChatPage) {
            pageStack.pop();
            prebuildChat.restart();
        }
    }

    // One column: the back button and the back swipe only scroll the row back to the list; the chat page would stay
    // beside it, still the active chat (no notifications for it, read receipts) and with whatever it showed (a
    // tooltip of the back button that a touch left "hovered"). Once it slid out, the chat is left and the page hidden;
    // the next chat opens in it, which is much faster than building a new page.
    Connections {
        target: root.pageStack
        function onCurrentIndexChanged() {
            if (root.twoColumns || !root.chatPage)
                return;
            if (root.pageStack.currentIndex === 0) {
                navTiming.begin("back to list");
                Sigmo.activeThread = "";
                leaveAfterBack.restart();
            } else {
                leaveAfterBack.stop();
                Sigmo.activeThread = root.chatPage.threadId;
            }
        }
    }
    Timer {
        id: leaveAfterBack
        interval: Kirigami.Units.longDuration * 2
        onTriggered: if (!root.twoColumns && root.chatPage && root.pageStack.currentIndex === 0) root.leaveChat()
    }
    function leaveChat() {
        chatPage.leave();
        chatPage.visible = false;
        spareChatPage = chatPage;
        chatPage = null;
        listMode = "full";
    }

    // Time from a navigation step to its first frame on screen, logged with sigmo.perf at level debug.
    NavigationTiming {
        id: navTiming
        window: root
    }

    // Diagnostics only (SIGMO_PERF_OFF, see PerfDiagnostics.h), to find out on a device what makes navigation slow:
    // "slide" no page animation at all, "fade" Kirigami's cross-fade of the pages off (they only slide), "avatars" no
    // pictures in avatars, "prebuild" no chat page built in the background.
    readonly property bool perfNoFade: Sigmo.perfOff("fade")
    Binding {
        when: Sigmo.perfOff("slide")
        target: root.pageStack.columnView
        property: "scrollDuration"
        value: 0
    }
    // Kirigami fades the pages through a Translate with opacity bindings it puts on each page (PageRow).
    pageStack.onPageInserted: (position, page) => {
        if (!perfNoFade || !page)
            return;
        const t = page.transform.length > 0 ? page.transform[0] : null;
        for (const b of (t && t.__opacityBindings) || [])
            b.when = false;
        page.transform = [];
        for (const bar of [page.Kirigami.ColumnView.globalHeader, page.Kirigami.ColumnView.globalFooter]) {
            if (bar)
                bar.transform = [];
        }
    }

    onActiveChanged: Sigmo.windowActive = active && visible
    onVisibleChanged: Sigmo.windowActive = active && visible

    // What the stack shows at its root: "start" (core not running), "chats" or "onboarding". The chats stay while the
    // device is unlinked and while it is set up again (read only, see ChatListPage).
    property string shownRoot
    function wantedRoot() {
        if (Sigmo.coreState !== "running")
            return "start";
        return Sigmo.hasAccount ? "chats" : "onboarding";
    }
    // Linking or registering an unlinked device again happens in a layer over the chats; it closes once that worked.
    property bool shownRegistered: false

    Connections {
        target: Sigmo
        // Compare against what the stack shows, not against a property bound to the account: such a binding may
        // already be updated when this handler runs, and the change would be missed.
        function onAccountChanged() {
            if (Sigmo.registered && !root.shownRegistered && root.shownRoot === "chats")
                root.pageStack.layers.clear();
            root.shownRegistered = Sigmo.registered;
            root.updateRoot();
        }
        function onCoreStateChanged() {
            root.updateRoot();
        }
        function onCommandFailed(id, cmd, error, text) {
            root.showPassiveNotification(text, "long");
        }
        function onErrorOccurred(scope, message) {
            root.showPassiveNotification(message, "long");
        }
        function onGroupLinkRequested() {
            root.openGroupLink(Sigmo.takeGroupLink());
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
    // ---- calls: the call page comes up for every new call (ringing here or started here) and on request (the
    // ringing notification, "back to the call"); it closes itself once the call has ended.
    property Kirigami.Page callPage: null
    readonly property bool callPageShown: !!callPage && callPage.visible
    Connections {
        target: Sigmo.call
        function onStarted() {
            if (Sigmo.hasAccount)
                root.showCall();
        }
        function onShowRequested() {
            root.showCall();
        }
    }
    function showCall() {
        if (!Sigmo.call.active && Sigmo.call.state !== "ended")
            return;
        if (callPage && pageStack.layers.find(p => p === callPage)) {
            while (pageStack.layers.depth > 1 && pageStack.layers.currentItem !== callPage)
                pageStack.layers.pop();
            return;
        }
        callPage = openCallPage();
        if (callPage)
            callPage.done.connect(closeCall);
    }
    // The call page over the whole window, without header.
    function openCallPage() {
        const page = openLayer("pages/CallPage.qml");
        if (page)
            page.globalToolBarStyle = Kirigami.ApplicationHeaderStyle.None;
        return page;
    }
    function closeCall() {
        while (callPage && pageStack.layers.find(p => p === callPage))
            pageStack.layers.pop();
    }

    Component.onCompleted: {
        shownRegistered = Sigmo.registered;
        resetStack();
        if (Sigmo.call.active)
            showCall();
        if (Sigmo.sendCaptchaToken.length > 0)
            openCaptchaDialog();
        // A group link that came in before the window existed.
        const link = Sigmo.takeGroupLink();
        if (link.length > 0)
            openGroupLink(link);
    }

    function openCaptchaDialog() {
        captchaDialog.error = "";
        captchaDialog.busy = false;
        captchaField.text = "";
        captchaDialog.open();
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
    // Pages this window created, in the column stack and in the layers; destroyed once they are removed.
    property var ownedPages: []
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
        navTiming.step("created");
        if (!page)
            return null;
        ownedPages = ownedPages.concat([page]);
        return pageStack.push(page);
    }

    // Kirigami's column view keeps a removed page as its own child, so the parent does not tell whose it is.
    pageStack.onPageRemoved: page => {
        if (page === spareChatPage)
            spareChatPage = null;
        if (!ownedPages.includes(page))
            return;
        ownedPages = ownedPages.filter(p => p !== page);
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

    function updateRoot() {
        if (wantedRoot() !== shownRoot)
            resetStack();
    }

    function resetStack() {
        if (chatIncubator)
            chatIncubator.forceCompletion();
        if (readyChatPage) {
            readyChatPage.destroy();
            readyChatPage = null;
        }
        pageStack.layers.clear();
        pageStack.clear();
        chatPage = null;
        chatListPage = null;
        Sigmo.activeThread = "";
        listMode = "full";
        shownRoot = wantedRoot();
        switch (shownRoot) {
        case "start":
            pushPage("pages/StartPage.qml");
            break;
        case "chats":
            chatListPage = pushPage("pages/ChatListPage.qml");
            prebuildChat.restart();
            // Linking again still runs (the window was closed meanwhile): its QR code comes back.
            if (Sigmo.accountState === "linking")
                setUpAgain("link", { started: true });
            break;
        default:
            pushPage("pages/WelcomePage.qml");
            // A linking that still runs (the window was closed meanwhile) shows its QR code again.
            if (Sigmo.accountState === "linking")
                pushPage("pages/LinkDevicePage.qml", { started: true });
        }
    }

    Timer {
        id: prebuildChat
        // After the list is on screen and its pictures are loading.
        interval: 1500
        onTriggered: root.prebuildChatPage()
    }
    // Builds a chat page in time slices between frames (asynchronous incubation).
    function prebuildChatPage() {
        if (shownRoot !== "chats" || chatPage || spareChatPage || readyChatPage || chatIncubator || Sigmo.perfOff("prebuild"))
            return;
        const component = Qt.createComponent(Qt.resolvedUrl("pages/ChatPage.qml"));
        if (component.status !== Component.Ready)
            return;
        const incubator = component.incubateObject(pageHolder, { threadId: "" }, Qt.Asynchronous);
        const done = () => {
            if (chatIncubator === incubator)
                chatIncubator = null;
            if (incubator.status !== Component.Ready)
                return;
            if (shownRoot === "chats" && !chatPage && !spareChatPage && !readyChatPage)
                readyChatPage = incubator.object;
            else
                incubator.object.destroy();
        };
        if (incubator.status !== Component.Loading) {
            done();
            return;
        }
        chatIncubator = incubator;
        incubator.onStatusChanged = status => {
            if (status !== Component.Loading)
                done();
        };
    }

    function openThread(thread) {
        if (!Sigmo.hasAccount || !thread)
            return;
        navTiming.begin(pageStack.depth < 2 || pageStack.get(1) !== chatPage ? "open chat" : "switch chat");
        pageStack.layers.clear();
        Sigmo.activeThread = thread;
        if (spareChatPage && pageStack.depth === 2 && pageStack.get(1) === spareChatPage) {
            chatPage = spareChatPage;
            spareChatPage = null;
            chatPage.visible = true;
            chatPage.enter(thread);
            pageStack.currentIndex = 1;
        } else if (pageStack.depth < 2 || pageStack.get(1) !== chatPage) {
            while (pageStack.depth > 1)
                pageStack.pop();
            if (chatIncubator)
                chatIncubator.forceCompletion();
            if (readyChatPage) {
                chatPage = readyChatPage;
                readyChatPage = null;
                chatPage.enter(thread);
                ownedPages = ownedPages.concat([chatPage]);
                pageStack.push(chatPage);
            } else {
                chatPage = pushPage("pages/ChatPage.qml", { threadId: thread });
            }
        } else {
            chatPage.threadId = thread;
            pageStack.currentIndex = 1;
        }
        navTiming.step("shown");
        const autoCollapse = Sigmo.settings && Sigmo.settings.autoCollapseWindow !== undefined ? Sigmo.settings.autoCollapseWindow : true;
        if (twoColumns && listMode === "full" && autoCollapse)
            listMode = uiSettings.collapseTo;
    }

    // Opens a chat at one of its messages (a search hit).
    function openMessage(thread, author, ts) {
        openThread(thread);
        if (chatPage)
            chatPage.showMessage(author, ts);
    }

    function closeThread() {
        pageStack.layers.clear();
        Sigmo.activeThread = "";
        while (pageStack.depth > 1)
            pageStack.pop();
        chatPage = null;
        listMode = "full";
        prebuildChat.restart();
    }

    // An unlinked device: link it again ("link") or register its number again ("register"). The same account keeps its
    // chats; the page closes when the device is registered.
    function setUpAgain(how, props) {
        return openLayer(how === "register" ? "pages/RegisterPage.qml" : "pages/LinkDevicePage.qml", props);
    }

    // Removes the chats of an unlinked device (the account data), after asking.
    function confirmRemoveAccount() {
        removeAccountDialog.open();
    }

    Kirigami.PromptDialog {
        id: removeAccountDialog
        title: i18nc("@title:dialog", "Remove chats?")
        subtitle: i18n("Messages, contacts and keys of the old account are removed from this device. Your chats stay on your other devices.")
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Remove")
                icon.name: "edit-delete"
                onTriggered: {
                    removeAccountDialog.close();
                    Sigmo.logout();
                }
            }
        ]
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

    // A group invite link: shows the group and offers to join.
    function openGroupLink(link) {
        if (!link)
            return;
        if (!Sigmo.registered) {
            showPassiveNotification(i18n("Set up Sigmo first, then open the group link again."), "long");
            return;
        }
        openLayer("pages/JoinGroupPage.qml", { link: link });
    }

    function openDetails(thread) {
        return openLayer("pages/ChatDetailsPage.qml", { threadId: thread });
    }

    // A person: the details of the chat with them (also when there is none yet), or the own profile. group: the
    // group they were tapped in, for their role there.
    function openPerson(aci, group) {
        if (aci === Sigmo.aci)
            return openLayer("pages/ProfilePage.qml");
        return openLayer("pages/ChatDetailsPage.qml", { threadId: Sigmo.threadForContact(aci), groupId: group || "" });
    }

    // Full-window pages (settings, profile, new chat, ...).
    function openLayer(file, props) {
        navTiming.begin("open " + file.replace(/^.*\//, "").replace(/\.qml$/, ""));
        const page = createPage(file, props);
        navTiming.step("created");
        if (!page)
            return null;
        ownedLayers = ownedLayers.concat([page]);
        // As Kirigami's pushDialogLayer does: on mobile a layer page otherwise falls back to the Titles style, whose
        // header leaves out the page actions, while the footer that would carry them stays off for a ToolBar row.
        page.globalToolBarStyle = pageStack.globalToolBar.style;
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

    // Brief confirmation of what the user just did ("Copied"): two seconds, above the message field of a shown chat.
    // Kirigami's passive notifications (errors, hints) sit at the bottom of the window, over that field, for seconds.
    function showConfirmation(text) {
        const chatShown = chatPage && chatPage.footer && pageStack.layers.depth <= 1
            && (twoColumns || pageStack.currentItem === chatPage);
        const overlay = confirmation.parent;
        const bottom = chatShown ? chatPage.footer.mapToItem(overlay, 0, 0).y : overlay.height;
        confirmation.text = text;
        confirmation.y = Math.round(bottom - confirmation.implicitHeight - Kirigami.Units.gridUnit);
        confirmation.open();
    }
    QQC2.ToolTip {
        id: confirmation
        objectName: "confirmation"
        parent: QQC2.Overlay.overlay
        delay: 0
        timeout: 2000
        x: Math.round((parent.width - width) / 2)
    }

    // ---- Preview hooks for the screenshot tool (tests/ui), which sets previewHooks on a window over MockCore. Off
    // in the app: some states run real commands (registration, linking).
    property bool previewHooks: false
    function preview(state, arg) {
        if (!previewHooks)
            return false;
        if (chatPage) {
            chatPage.closePopups();
            chatPage.clearSelection();
        }
        captchaDialog.close();
        confirmation.close();
        // Hints of an earlier state (an incoming call, say) would show in the next ones.
        for (let i = 0; i < 10; ++i)
            hidePassiveNotification();
        pageStack.layers.clear();
        if (!Sigmo.hasAccount)
            resetStack();
        if (Sigmo.hasAccount) {
            if (chatListPage) {
                chatListPage.showArchive = state === "archive";
                chatListPage.previewSearch(state === "listsearch" ? arg : "");
            }
            if (pageStack.depth > 1 && state !== "chat" && state !== "back" && !state.startsWith("menu") && state !== "whoreacted" && state !== "select" && state !== "details" && state !== "person" && state !== "reactions" && state !== "search" && state !== "call" && state !== "copied")
                closeThread();
        }
        switch (state) {
        case "chatlist":
            listMode = "full";
            return true;
        case "unlinked":
            // The chat list of a device the phone unlinked (preview.cpp asks the demo service for that first).
            listMode = "full";
            return Sigmo.accountState === "unlinked";
        case "relink":
            // Linking an unlinked device again, over its chats.
            return setUpAgain(arg === "register" ? "register" : "link") !== null;
        case "back":
            // As the back button of a chat: back to the list, the page stays for the next chat.
            pageStack.goBack();
            return true;
        case "listsearch":
            // arg: text for the search in the chat list
            listMode = "full";
            return arg.length > 0;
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
        case "menu-newest":
        case "menu-middle":
        case "menu-oldest":
            // The menu on the newest, middle or topmost message on screen.
            openThread(arg);
            return chatPage ? chatPage.previewMenu(false, state.substring(5)) : false;
        case "whoreacted":
            // Who reacted to the newest message on screen with reactions.
            openThread(arg);
            return chatPage ? chatPage.previewReactions() : false;
        case "select":
            // Selecting: the two newest messages with a menu.
            openThread(arg);
            return chatPage ? chatPage.previewSelect() : false;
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
        case "person": {
            // A member of the group arg, preferably one without a chat of their own.
            const others = ((Sigmo.group(arg) || {}).members || []).filter(m => m.aci !== Sigmo.aci);
            const member = others.find(m => !Sigmo.thread(Sigmo.threadForContact(m.aci)).id) || others[0];
            if (!member)
                return false;
            openThread(arg);
            openPerson(member.aci, arg);
            return true;
        }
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
        case "joingroup": {
            // arg: a chat whose newest message carries an invite link
            const link = /https:\/\/signal\.group\/#\S+/.exec((Sigmo.thread(arg) || {}).last_snippet || "");
            if (!link)
                return false;
            openGroupLink(link[0]);
            return true;
        }
        case "newgroup":
        case "groupname": {
            // arg (optional): a chat with a person, picked as member; "groupname": the naming step
            const page = openLayer("pages/NewGroupPage.qml");
            if (page && arg.startsWith("c:"))
                page.previewSelect(arg.substring(2));
            if (page && state === "groupname")
                page.step = "details";
            return true;
        }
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
        case "mention":
        case "stickers":
        case "poll":
        case "schedule":
        case "scheduled":
        case "voice":
            openThread(arg);
            return chatPage ? chatPage.previewComposer(state) : false;
        case "search":
            openThread(arg);
            return chatPage ? chatPage.previewSearch("Treffpunkt") : false;
        case "copied":
            openThread(arg);
            showConfirmation(i18n("Copied"));
            return true;
        case "captcha":
            openCaptchaDialog();
            return true;
        case "calls":
            openLayer("pages/CallLogPage.qml");
            return true;
        case "call":
            // The call (preview.cpp lets a demo person call first, or answers): its page.
            showCall();
            return callPage !== null;
        case "callbar":
            // The call goes on behind the chat list.
            listMode = "full";
            return Sigmo.call.active;
        case "callpage":
            // The page without a call (load check).
            return openCallPage() !== null;
        case "starting":
        case "dberror":
        case "keyerror":
            return shownRoot === "start";
        case "welcome":
        case "register":
        case "link":
            // From the welcome page, also when a linking page of an earlier state is still open.
            while (pageStack.depth > 1)
                pageStack.pop();
            if (pageStack.currentItem && pageStack.currentItem.previewStep)
                return pageStack.currentItem.previewStep(state, arg);
            return false;
        }
        return false;
    }
}

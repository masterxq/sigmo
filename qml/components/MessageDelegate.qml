// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// One message in the chat: optional day separator, then a system line, a call line or a bubble with quote,
// attachments, text, time/status and reactions. A tap opens the message's menu, a long press starts the selection,
// swiping left replies. While selecting, a tap anywhere on the row selects or deselects it.
Item {
    id: root

    required property int index
    required property var messageId
    required property string author
    required property string authorName
    required property bool outgoing
    required property var timestamp
    required property string status
    required property string body
    required property bool edited
    required property bool deleted
    required property string kind
    required property var quote
    required property var reactions
    required property var attachments
    required property var expiresIn
    required property bool firstOfGroup
    required property bool lastOfGroup
    required property bool showDay
    required property string dayText
    required property string timeText
    required property color authorColor
    required property var mentions
    required property var styles
    required property var viewOnce
    required property var poll
    required property var story
    required property var storyReply
    required property var sharedContacts
    // Kind "call": {call_id, direction, video, outcome, duration_ms, group, creator}
    required property var call

    property bool isGroup: false
    property real maxBubbleWidth: Kirigami.Units.gridUnit * 20
    property bool selected: false
    // The chat selects messages: taps select, swiping is off; checked marks this one.
    property bool selecting: false
    property bool checked: false
    // Bubble and reactions, as the menu shows them above the dimmed chat: focusRect() is their part of bubbleItem.
    readonly property Item bubbleItem: bubbleColumn
    function focusRect() {
        let x0 = bubbleArea.x, x1 = bubbleArea.x + bubbleArea.width;
        if (reactionRow.visible) {
            x0 = Math.min(x0, reactionRow.x);
            x1 = Math.max(x1, reactionRow.x + reactionRow.width);
        }
        return Qt.rect(x0, 0, x1 - x0, bubbleColumn.height);
    }
    // Whether a point of the row is on the bubble or its reactions (not on the empty space beside them).
    function onBubble(point) {
        const p = bubbleColumn.mapFromItem(root, point.x, point.y);
        const r = focusRect();
        return p.x >= r.x && p.x < r.x + r.width && p.y >= r.y && p.y < r.y + r.height;
    }
    // Messages that can be selected and have a menu: not system or call lines.
    readonly property bool actionable: !system && !isCall
    // The chat can call: a call line offers to call back, or to join the group call that still runs.
    property bool canCall: false
    // call_id of the group's running call (thread.group_call) while this device is not in it, "" otherwise.
    property string runningCallId: ""
    // Search text to mark in the body ("" for none).
    property string highlightText: ""

    // A tap on the message (not on a link, a picture or a button in it), or a right click.
    signal tapped()
    signal held()
    signal reply()
    // The author's picture or name in a group was tapped.
    signal authorClicked()
    signal quoteClicked(string author, var ts)
    signal imageClicked(string path)
    signal attachmentClicked(int index)
    signal reactionsTapped()
    signal mentionClicked(string aci)
    // View-once media of someone else, not seen yet, was tapped.
    signal viewOnceClicked()
    signal pollVote(var options)
    signal pollEnd()
    signal callBack(bool video)

    readonly property bool system: kind === "system"
    readonly property bool isCall: kind === "call"
    readonly property bool isStory: kind === "story"
    // View-once media is never shown inline.
    readonly property var media: viewOnce ? [] : (attachments || [])
    readonly property var stickers: media.filter(a => !!a.sticker)
    readonly property var images: media.filter(a => !a.sticker && (a.mime || "").startsWith("image/"))
    readonly property var audios: media.filter(a => !a.sticker && (a.mime || "").startsWith("audio/"))
    readonly property var files: media.filter(a => !a.sticker && !(a.mime || "").startsWith("image/") && !(a.mime || "").startsWith("audio/"))
    // Covered text (spoiler) was tapped open.
    property bool spoilersRevealed: false
    // A text story brings its own colors.
    readonly property bool coloredStory: isStory && !!story && !!story.background && images.length === 0
    readonly property bool imageOnly: !deleted && !isStory && !storyReply && images.length > 0 && body.length === 0 && !quote && files.length === 0 && audios.length === 0
    // A sticker is shown on its own, without a bubble.
    readonly property bool stickerOnly: !deleted && stickers.length > 0 && body.length === 0 && !quote
    // No padding, footer as overlay.
    readonly property bool bare: imageOnly || stickerOnly
    readonly property bool showAvatar: isGroup && !outgoing && !system && !isCall
    readonly property real avatarSize: Math.round(Kirigami.Units.gridUnit * 1.8)
    readonly property real sidePadding: Kirigami.Units.largeSpacing

    width: ListView.view ? ListView.view.width : implicitWidth
    implicitHeight: column.implicitHeight

    // System messages carry a machine-readable body ("code" or "code:arg"); plain text is shown as is.
    // Own changes get sentences of their own ("You changed …"), so languages can conjugate for "you".
    function systemText(body, self, who) {
        const m = /^([a-z_]+)(?::(.*))?$/.exec(body);
        if (!m)
            return body;
        const code = m[1], arg = m[2] || "";
        const actor = who || i18nc("someone changed something", "Someone");
        switch (code) {
        case "group_created":
            return self ? i18n("You created the group.") : i18n("%1 created the group.", actor);
        case "group_update":
            return self ? i18n("You updated the group.") : i18n("%1 updated the group.", actor);
        case "group_title":
            if (self)
                return arg ? i18n("You changed the group name to \"%1\".", arg) : i18n("You changed the group name.");
            return arg ? i18n("%1 changed the group name to \"%2\".", actor, arg) : i18n("%1 changed the group name.", actor);
        case "group_description":
            return self ? i18n("You changed the group description.") : i18n("%1 changed the group description.", actor);
        case "group_avatar":
            return self ? i18n("You changed the group picture.") : i18n("%1 changed the group picture.", actor);
        case "member_added":
            return self ? i18n("You added %1.", arg) : i18n("%1 added %2.", actor, arg);
        case "member_removed":
            return self ? i18n("You removed %1.", arg) : i18n("%1 removed %2.", actor, arg);
        case "member_joined":
            return self && !arg ? i18n("You joined the group.") : i18n("%1 joined the group.", arg || actor);
        case "member_left":
            return self && !arg ? i18n("You left the group.") : i18n("%1 left the group.", arg || actor);
        case "expire_timer": {
            const secs = parseInt(arg) || 0;
            if (secs === 0)
                return self ? i18n("You turned off disappearing messages.") : i18n("%1 turned off disappearing messages.", actor);
            const text = Sigmo.formatExpiry(secs);
            return self ? i18n("You set disappearing messages to %1.", text) : i18n("%1 set disappearing messages to %2.", actor, text);
        }
        case "join_requested":
            return i18n("You asked to join the group. An admin has to approve your request.");
        case "join_request_approved":
            return self ? i18n("Your request to join was approved.") : i18n("%1 approved your request to join.", actor);
        case "join_request_declined":
            return self ? i18n("You withdrew your request to join.") : i18n("%1 declined your request to join.", actor);
        case "identity_changed": return i18n("The safety number with %1 has changed.", arg || actor);
        case "poll_ended":
            return self ? i18n("You ended the poll \"%1\".", arg) : i18n("%1 ended the poll \"%2\".", actor, arg);
        case "message_pinned":
            return self ? i18n("You pinned a message. Sigmo does not show pinned messages yet.")
                        : i18n("%1 pinned a message. Sigmo does not show pinned messages yet.", actor);
        case "message_unpinned":
            return self ? i18n("You unpinned a message.") : i18n("%1 unpinned a message.", actor);
        case "group_call":
            return self ? i18n("You started a group call.") : i18n("%1 started a group call.", actor);
        case "payment":
            return self ? i18n("You sent a payment. Sigmo cannot show payments; see your phone.")
                        : i18n("%1 sent a payment. Sigmo cannot show payments; see your phone.", actor);
        case "gift_badge":
            return self ? i18n("You sent a badge as a gift. Sigmo cannot show it; see your phone.")
                        : i18n("%1 sent a badge as a gift. Sigmo cannot show it; see your phone.", actor);
        case "unsupported":
            return self ? i18n("You sent a message that this version of Sigmo cannot show. See your phone.")
                        : i18n("%1 sent a message that this version of Sigmo cannot show. See your phone.", actor);
        case "profile_changed":
            return self ? i18n("You changed your profile.") : i18n("%1 changed their profile.", actor);
        case "send_failed":
            if (arg === "not_linked")
                return i18n("Message not sent: this device is not linked.");
            if (arg === "too_late")
                return i18n("Scheduled message not sent: too late for its time.");
            return i18n("Message not sent.");
        }
        return i18n("Chat settings were changed.");
    }

    // "Missed video call", "Outgoing call · 3:24", "Mia started a group call", ...
    function callText(c) {
        const text = Style.callText(c);
        return c.outcome === "accepted" && c.duration_ms > 0 ? i18nc("kind of call · duration", "%1 · %2", text, Style.formatDuration(c.duration_ms)) : text;
    }

    // A part with an action of its own (picture, name) took the tap; the message itself does not react to it.
    property bool tapClaimed: false
    function claimTap() {
        tapClaimed = true;
    }

    function flash() {
        flashAnim.restart();
    }

    Rectangle {
        id: flashRect
        anchors.fill: parent
        color: Style.accent
        opacity: root.selected || root.checked ? 0.15 : 0
        SequentialAnimation {
            id: flashAnim
            NumberAnimation { target: flashRect; property: "opacity"; to: 0.25; duration: 150 }
            PauseAnimation { duration: 500 }
            NumberAnimation { target: flashRect; property: "opacity"; to: 0; duration: 600 }
        }
    }

    ColumnLayout {
        id: column
        width: parent.width
        spacing: 0

        // ---- day separator
        Loader {
            active: root.showDay
            visible: active
            Layout.fillWidth: true
            sourceComponent: Item {
                implicitHeight: dayPill.implicitHeight + Kirigami.Units.largeSpacing * 2
                Rectangle {
                    id: dayPill
                    anchors.centerIn: parent
                    implicitWidth: dayLabel.implicitWidth + Kirigami.Units.largeSpacing * 2
                    implicitHeight: dayLabel.implicitHeight + Kirigami.Units.smallSpacing * 1.5
                    radius: height / 2
                    color: Style.incomingBubble(Kirigami.Theme)
                    QQC2.Label {
                        id: dayLabel
                        anchors.centerIn: parent
                        text: root.dayText
                        font.pointSize: Style.smallPt
                        font.weight: Font.DemiBold
                        color: Style.subtle(Kirigami.Theme)
                    }
                }
            }
        }

        Item {
            implicitHeight: root.firstOfGroup ? Kirigami.Units.largeSpacing : 2
        }

        // ---- system line ("Lena created the group.")
        Loader {
            active: root.system
            visible: active
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.gridUnit * 2
            Layout.rightMargin: Kirigami.Units.gridUnit * 2
            Layout.bottomMargin: Kirigami.Units.smallSpacing
            sourceComponent: QQC2.Label {
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.Wrap
                text: root.systemText(root.body, root.outgoing, root.authorName)
                font.pointSize: Style.smallPt
                color: Style.subtle(Kirigami.Theme)
            }
        }

        // ---- call line: how a call went; one that did not come about offers to call again
        Loader {
            active: root.isCall
            visible: active
            Layout.fillWidth: true
            sourceComponent: Item {
                id: callLine
                readonly property var c: root.call || ({})
                readonly property bool incoming: c.direction === "incoming"
                // Rang here and was not taken (a group call that only ran is no missed one).
                readonly property bool missed: incoming && c.outcome !== "accepted" && c.outcome !== "started"
                // The group call of this line still runs, without this device.
                readonly property bool joinable: !!c.group && root.runningCallId.length > 0 && root.runningCallId === c.call_id
                implicitHeight: callPill.implicitHeight + Kirigami.Units.smallSpacing
                Rectangle {
                    id: callPill
                    anchors.horizontalCenter: parent.horizontalCenter
                    width: Math.min(implicitWidth, parent.width - Kirigami.Units.gridUnit * 2)
                    implicitWidth: callRow.implicitWidth + Kirigami.Units.largeSpacing * 2
                    implicitHeight: Math.max(callRow.implicitHeight + Kirigami.Units.largeSpacing, Style.touchTarget)
                    radius: Style.bubbleRadius
                    color: Style.incomingBubble(Kirigami.Theme)
                    RowLayout {
                        id: callRow
                        anchors.fill: parent
                        anchors.leftMargin: Kirigami.Units.largeSpacing
                        anchors.rightMargin: callBackButton.visible ? 0 : Kirigami.Units.largeSpacing
                        spacing: Kirigami.Units.smallSpacing
                        Kirigami.Icon {
                            source: callLine.c.video ? "camera-video"
                                  : callLine.missed ? "call-missed"
                                  : callLine.incoming ? "call-incoming" : "call-outgoing"
                            color: callLine.missed ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.textColor
                            implicitWidth: Kirigami.Units.iconSizes.small
                            implicitHeight: implicitWidth
                        }
                        QQC2.Label {
                            objectName: "callLineText"
                            Layout.fillWidth: true
                            text: root.callText(callLine.c)
                            elide: Text.ElideRight
                        }
                        QQC2.Label {
                            text: root.timeText
                            font.pointSize: Style.smallPt
                            color: Style.subtle(Kirigami.Theme)
                        }
                        QQC2.ToolButton {
                            id: callBackButton
                            objectName: callLine.joinable ? "joinCallButton" : "callBackButton"
                            visible: root.canCall && (callLine.joinable || (!callLine.c.group && callLine.c.outcome !== "accepted"))
                            implicitHeight: Style.touchTarget
                            text: callLine.joinable ? i18nc("@action:button join the group call", "Join")
                                : callLine.incoming ? i18nc("@action:button", "Call back") : i18nc("@action:button", "Call again")
                            onClicked: root.callBack(!!callLine.c.video)
                        }
                    }
                }
            }
        }

        // ---- normal message
        RowLayout {
            id: messageRow
            visible: !root.system && !root.isCall
            Layout.fillWidth: true
            Layout.leftMargin: root.sidePadding + (root.selecting ? checkMark.width + Kirigami.Units.largeSpacing : 0)
            Layout.rightMargin: root.sidePadding
            spacing: Kirigami.Units.smallSpacing
            layoutDirection: root.outgoing ? Qt.RightToLeft : Qt.LeftToRight
            transform: Translate { x: swipe.offset }

            // avatar column in groups (only on the last bubble of a run)
            Item {
                visible: root.showAvatar
                Layout.alignment: Qt.AlignBottom
                Layout.bottomMargin: reactionRow.visible ? reactionRow.height - Kirigami.Units.smallSpacing : 0
                implicitWidth: root.avatarSize
                implicitHeight: root.avatarSize
                Loader {
                    active: root.showAvatar && root.lastOfGroup
                    anchors.fill: parent
                    sourceComponent: ThreadAvatar {
                        objectName: "authorAvatar"
                        TapHandler {
                            margin: Math.max(0, (Style.touchTarget - root.avatarSize) / 2)
                            onTapped: root.authorClicked()
                        }
                        key: "c:" + root.author
                        path: {
                            Sigmo.phoneBookActive; // re-evaluate when the phone book changes
                            return Sigmo.contactAvatar(root.author, "");
                        }
                        name: root.authorName
                    }
                }
            }

            ColumnLayout {
                id: bubbleColumn
                spacing: 0
                Layout.maximumWidth: root.maxBubbleWidth

                Item {
                    id: bubbleArea
                    Layout.alignment: root.outgoing ? Qt.AlignRight : Qt.AlignLeft
                    implicitWidth: bubble.implicitWidth
                    implicitHeight: bubble.implicitHeight

                    Kirigami.ShadowedRectangle {
                        id: bubble
                        readonly property real pad: root.bare ? 0 : Kirigami.Units.largeSpacing
                        readonly property real r: Style.bubbleRadius
                        readonly property real j: Style.bubbleJoinRadius
                        anchors.fill: parent
                        implicitWidth: Math.min(root.maxBubbleWidth, content.implicitWidth + pad * 2)
                        implicitHeight: content.implicitHeight + (root.bare ? 0 : Kirigami.Units.smallSpacing * 3)
                        color: root.deleted || root.stickerOnly ? "transparent" : root.coloredStory ? root.story.background
                             : root.outgoing ? Style.outgoingBubble : Style.incomingBubble(Kirigami.Theme)
                        border.width: root.deleted ? 1 : 0
                        border.color: Kirigami.ColorUtils.linearInterpolation(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.2)
                        corners.topLeftRadius: !root.outgoing && !root.firstOfGroup ? j : r
                        corners.bottomLeftRadius: !root.outgoing && !root.lastOfGroup ? j : r
                        corners.topRightRadius: root.outgoing && !root.firstOfGroup ? j : r
                        corners.bottomRightRadius: root.outgoing && !root.lastOfGroup ? j : r

                        ColumnLayout {
                            id: content
                            x: bubble.pad
                            y: root.bare ? 0 : Kirigami.Units.smallSpacing * 1.5
                            width: bubble.width - bubble.pad * 2
                            spacing: Kirigami.Units.smallSpacing

                            // author name in groups
                            QQC2.Label {
                                visible: root.isGroup && !root.outgoing && root.firstOfGroup && !root.bare
                                text: root.authorName
                                color: Kirigami.ColorUtils.brightnessForColor(Kirigami.Theme.backgroundColor) === Kirigami.ColorUtils.Dark
                                       ? Qt.lighter(root.authorColor, 1.6) : root.authorColor
                                font.weight: Font.DemiBold
                                font.pointSize: Style.smallPt
                                elide: Text.ElideRight
                                Layout.fillWidth: true
                                TapHandler {
                                    margin: Kirigami.Units.smallSpacing
                                    onTapped: {
                                        root.claimTap();
                                        root.authorClicked();
                                    }
                                }
                            }

                            // story / reply to a story
                            Loader {
                                active: (root.isStory || !!root.storyReply) && !root.deleted
                                visible: active
                                Layout.fillWidth: true
                                sourceComponent: QQC2.Label {
                                    text: {
                                        if (root.isStory)
                                            return i18nc("message is a story", "📖 Story · visible for 24 hours");
                                        const r = root.storyReply;
                                        if (!r)
                                            return "";
                                        const theirs = r.author === Sigmo.aci ? "" : r.author_name;
                                        if (r.reaction)
                                            return theirs ? i18nc("%1 emoji, %2 name", "Reacted %1 to %2's story", r.reaction, theirs)
                                                          : i18nc("%1 emoji", "Reacted %1 to your story", r.reaction);
                                        return theirs ? i18nc("%1 name", "Replied to %1's story", theirs) : i18n("Replied to your story");
                                    }
                                    wrapMode: Text.Wrap
                                    font.pointSize: Style.smallPt
                                    font.italic: true
                                    color: root.coloredStory ? (root.story.foreground || "white") : root.outgoing ? Style.outgoingSubtle : Style.subtle(Kirigami.Theme)
                                }
                            }

                            // quote
                            Loader {
                                active: !!root.quote && !root.deleted
                                visible: active
                                Layout.fillWidth: true
                                Layout.minimumWidth: Math.min(implicitWidth, root.maxBubbleWidth - bubble.pad * 2)
                                sourceComponent: QQC2.AbstractButton {
                                    id: quoteBox
                                    implicitWidth: quoteCol.implicitWidth + Kirigami.Units.largeSpacing * 2
                                    implicitHeight: quoteCol.implicitHeight + Kirigami.Units.smallSpacing * 2
                                    onClicked: root.quoteClicked(root.quote.author, root.quote.ts)
                                    background: Rectangle {
                                        radius: Kirigami.Units.smallSpacing * 2
                                        color: root.outgoing ? Qt.rgba(1, 1, 1, 0.18) : Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.04)
                                        Rectangle {
                                            width: 3
                                            radius: 1.5
                                            anchors.left: parent.left
                                            anchors.top: parent.top
                                            anchors.bottom: parent.bottom
                                            anchors.margins: 0
                                            color: root.outgoing ? "white" : Sigmo.avatarColor("c:" + (root.quote ? root.quote.author : ""))
                                        }
                                    }
                                    contentItem: ColumnLayout {
                                        id: quoteCol
                                        spacing: 0
                                        QQC2.Label {
                                            Layout.fillWidth: true
                                            Layout.leftMargin: Kirigami.Units.smallSpacing
                                            text: root.quote ? (root.quote.author === Sigmo.aci ? i18nc("quote author", "You") : root.quote.author_name) : ""
                                            font.weight: Font.DemiBold
                                            font.pointSize: Style.smallPt
                                            color: root.outgoing ? Style.outgoingText : Kirigami.Theme.textColor
                                            elide: Text.ElideRight
                                        }
                                        QQC2.Label {
                                            Layout.fillWidth: true
                                            Layout.leftMargin: Kirigami.Units.smallSpacing
                                            text: root.quote ? (root.quote.body || i18n("Attachment")) : ""
                                            font.pointSize: Style.smallPt
                                            color: root.outgoing ? Style.outgoingSubtle : Style.subtle(Kirigami.Theme)
                                            elide: Text.ElideRight
                                            maximumLineCount: 2
                                            wrapMode: Text.Wrap
                                        }
                                    }
                                }
                            }

                            // images
                            Repeater {
                                model: root.deleted ? [] : root.images
                                delegate: Item {
                                    id: imageItem
                                    required property var modelData
                                    // Height per width: of the loaded picture, else as sent, else 3:4.
                                    readonly property real aspect: img.status === Image.Ready && img.implicitWidth > 0 ? img.implicitHeight / img.implicitWidth
                                        : modelData.width > 0 && modelData.height > 0 ? modelData.height / modelData.width : 0.75
                                    readonly property real maxW: Math.min(root.maxBubbleWidth - bubble.pad * 2, Kirigami.Units.gridUnit * 15)
                                    readonly property real maxH: Kirigami.Units.gridUnit * 18
                                    readonly property real minSide: Kirigami.Units.gridUnit * 6
                                    // Fits into maxW x maxH with the picture's proportions; only very long strips are cropped
                                    // (to minSide across).
                                    implicitWidth: Math.max(Math.min(maxW, maxH / aspect), Math.min(maxW, minSide))
                                    implicitHeight: Math.max(minSide, Math.min(maxH, implicitWidth * aspect))
                                    Layout.preferredWidth: implicitWidth
                                    Layout.preferredHeight: implicitHeight

                                    // The full file once downloaded; until then the thumbnail (if any) and a download badge.
                                    readonly property string state: modelData.state || "remote"
                                    readonly property bool ready: state === "ready" && (modelData.file || "").length > 0

                                    // Placeholder until the picture is there.
                                    Kirigami.ShadowedRectangle {
                                        id: imgFrame
                                        anchors.fill: parent
                                        radius: root.imageOnly ? Style.bubbleRadius : Kirigami.Units.smallSpacing * 2
                                        corners.topLeftRadius: root.imageOnly ? bubble.corners.topLeftRadius : radius
                                        corners.topRightRadius: root.imageOnly ? bubble.corners.topRightRadius : radius
                                        corners.bottomLeftRadius: root.imageOnly ? bubble.corners.bottomLeftRadius : radius
                                        corners.bottomRightRadius: root.imageOnly ? bubble.corners.bottomRightRadius : radius
                                        color: Style.incomingBubble(Kirigami.Theme)
                                    }
                                    Image {
                                        id: img
                                        anchors.fill: parent
                                        source: Sigmo.fileUrl(imageItem.modelData.thumb || (imageItem.ready ? imageItem.modelData.file : ""))
                                        fillMode: Image.PreserveAspectCrop
                                        asynchronous: true
                                        sourceSize.width: Math.round(imageItem.maxW * 2)
                                        // Rounded corners through a layer, as Kirigami.Avatar does: the layer holds the cropped
                                        // picture, while a ShadowedTexture fed with the Image would stretch its whole texture.
                                        // The software renderer has no layers and shows square corners.
                                        layer.enabled: GraphicsInfo.api !== GraphicsInfo.Software
                                        layer.effect: Kirigami.ShadowedTexture {
                                            radius: imgFrame.radius
                                            corners.topLeftRadius: imgFrame.corners.topLeftRadius
                                            corners.topRightRadius: imgFrame.corners.topRightRadius
                                            corners.bottomLeftRadius: imgFrame.corners.bottomLeftRadius
                                            corners.bottomRightRadius: imgFrame.corners.bottomRightRadius
                                        }
                                    }
                                    // Download state: badge with size, spinner while loading, error with retry.
                                    Rectangle {
                                        anchors.centerIn: parent
                                        visible: !imageItem.ready || img.status === Image.Loading
                                        width: Math.max(Style.touchTarget, badgeColumn.implicitWidth + Kirigami.Units.largeSpacing * 2)
                                        height: badgeColumn.implicitHeight + Kirigami.Units.largeSpacing * 2
                                        radius: Kirigami.Units.largeSpacing
                                        color: Qt.rgba(0, 0, 0, 0.55)
                                        ColumnLayout {
                                            id: badgeColumn
                                            anchors.centerIn: parent
                                            spacing: Kirigami.Units.smallSpacing
                                            QQC2.BusyIndicator {
                                                Layout.alignment: Qt.AlignHCenter
                                                visible: running
                                                running: imageItem.state === "loading" || img.status === Image.Loading
                                                implicitWidth: Kirigami.Units.iconSizes.medium
                                                implicitHeight: implicitWidth
                                            }
                                            Kirigami.Icon {
                                                Layout.alignment: Qt.AlignHCenter
                                                visible: !imageItem.ready && imageItem.state !== "loading"
                                                source: imageItem.state === "failed" ? "dialog-warning" : "download"
                                                implicitWidth: Kirigami.Units.iconSizes.medium
                                                implicitHeight: implicitWidth
                                                color: "white"
                                                isMask: true
                                            }
                                            QQC2.Label {
                                                Layout.alignment: Qt.AlignHCenter
                                                visible: !imageItem.ready
                                                text: imageItem.state === "failed" ? i18nc("image download", "Failed, tap to retry")
                                                    : imageItem.state === "loading" ? i18nc("image download", "Loading…")
                                                    : Sigmo.formatSize(imageItem.modelData.size || 0)
                                                font.pointSize: Style.smallPt
                                                color: "white"
                                            }
                                        }
                                    }
                                    TapHandler {
                                        enabled: !root.selecting
                                        onTapped: {
                                            root.claimTap();
                                            if (imageItem.ready)
                                                root.imageClicked(imageItem.modelData.file);
                                            else if (imageItem.state !== "loading")
                                                root.attachmentClicked(imageItem.modelData.index);
                                        }
                                    }
                                }
                            }

                            // sticker (webp, transparent background)
                            Repeater {
                                model: root.deleted ? [] : root.stickers
                                delegate: Item {
                                    id: stickerItem
                                    required property var modelData
                                    readonly property real size: Math.round(Kirigami.Units.gridUnit * 8.5)
                                    implicitWidth: size
                                    implicitHeight: size
                                    Layout.preferredWidth: size
                                    Layout.preferredHeight: size
                                    Image {
                                        id: stickerImage
                                        anchors.fill: parent
                                        source: stickerItem.modelData.state === "ready" ? Sigmo.fileUrl(stickerItem.modelData.file || stickerItem.modelData.thumb) : ""
                                        fillMode: Image.PreserveAspectFit
                                        asynchronous: true
                                        sourceSize.width: Math.round(stickerItem.size * 2)
                                        sourceSize.height: Math.round(stickerItem.size * 2)
                                    }
                                    // Not downloaded (or not decodable): a placeholder that loads it on tap.
                                    Rectangle {
                                        anchors.fill: parent
                                        visible: stickerImage.status !== Image.Ready
                                        radius: Style.bubbleRadius
                                        color: Style.incomingBubble(Kirigami.Theme)
                                        Kirigami.Icon {
                                            anchors.centerIn: parent
                                            visible: stickerItem.modelData.state !== "loading"
                                            implicitWidth: Kirigami.Units.iconSizes.medium
                                            implicitHeight: implicitWidth
                                            source: stickerItem.modelData.state === "ready" ? "image-missing" : "download"
                                            color: Style.subtle(Kirigami.Theme)
                                        }
                                        QQC2.BusyIndicator {
                                            anchors.centerIn: parent
                                            running: stickerItem.modelData.state === "loading"
                                            visible: running
                                        }
                                    }
                                    TapHandler {
                                        enabled: !root.selecting && stickerItem.modelData.state !== "ready"
                                        onTapped: {
                                            root.claimTap();
                                            root.attachmentClicked(stickerItem.modelData.index);
                                        }
                                    }
                                }
                            }

                            // voice messages and audio files
                            Repeater {
                                model: root.deleted ? [] : root.audios
                                delegate: AudioAttachment {
                                    required property var modelData
                                    attachment: modelData
                                    outgoing: root.outgoing
                                    Layout.preferredWidth: Math.min(root.maxBubbleWidth - bubble.pad * 2, Kirigami.Units.gridUnit * 14)
                                    onDownloadRequested: root.attachmentClicked(modelData.index)
                                }
                            }

                            // other files
                            Repeater {
                                model: root.deleted ? [] : root.files
                                delegate: QQC2.AbstractButton {
                                    id: fileItem
                                    required property var modelData
                                    Layout.fillWidth: true
                                    implicitWidth: fileRow.implicitWidth
                                    implicitHeight: fileRow.implicitHeight + Kirigami.Units.smallSpacing
                                    onClicked: root.attachmentClicked(modelData.index)
                                    onPressAndHold: root.held()
                                    contentItem: RowLayout {
                                        id: fileRow
                                        spacing: Kirigami.Units.largeSpacing
                                        Rectangle {
                                            implicitWidth: Math.round(Kirigami.Units.gridUnit * 2.2)
                                            implicitHeight: implicitWidth
                                            radius: width / 2
                                            color: root.outgoing ? Qt.rgba(1, 1, 1, 0.2) : Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Style.accent, 0.2)
                                            Kirigami.Icon {
                                                anchors.centerIn: parent
                                                implicitWidth: Kirigami.Units.iconSizes.smallMedium
                                                implicitHeight: implicitWidth
                                                source: fileItem.modelData.state === "ready" ? "document-open" : "download"
                                                color: root.outgoing ? "white" : Style.accentText
                                                isMask: true
                                                visible: fileItem.modelData.state !== "loading"
                                            }
                                            QQC2.BusyIndicator {
                                                anchors.fill: parent
                                                running: fileItem.modelData.state === "loading"
                                                visible: running
                                            }
                                        }
                                        ColumnLayout {
                                            spacing: 0
                                            Layout.fillWidth: true
                                            QQC2.Label {
                                                Layout.fillWidth: true
                                                Layout.maximumWidth: root.maxBubbleWidth - Kirigami.Units.gridUnit * 4
                                                text: fileItem.modelData.name || i18n("File")
                                                elide: Text.ElideMiddle
                                                color: root.outgoing ? Style.outgoingText : Kirigami.Theme.textColor
                                            }
                                            QQC2.Label {
                                                text: Sigmo.formatSize(fileItem.modelData.size || 0)
                                                font.pointSize: Style.smallPt
                                                color: root.outgoing ? Style.outgoingSubtle : Style.subtle(Kirigami.Theme)
                                            }
                                        }
                                    }
                                }
                            }

                            // view-once media: opened once, then gone
                            Loader {
                                active: !!root.viewOnce && !root.deleted
                                visible: active
                                Layout.fillWidth: true
                                sourceComponent: QQC2.AbstractButton {
                                    id: viewOnceItem
                                    readonly property bool viewed: !!root.viewOnce && root.viewOnce.viewed
                                    readonly property string mime: root.viewOnce ? root.viewOnce.mime || "" : ""
                                    implicitWidth: viewOnceRow.implicitWidth
                                    implicitHeight: Math.max(Style.touchTarget, viewOnceRow.implicitHeight)
                                    enabled: !viewed && !root.outgoing
                                    onClicked: root.viewOnceClicked()
                                    onPressAndHold: root.held()
                                    contentItem: RowLayout {
                                        id: viewOnceRow
                                        spacing: Kirigami.Units.largeSpacing
                                        Kirigami.Icon {
                                            implicitWidth: Kirigami.Units.iconSizes.smallMedium
                                            implicitHeight: implicitWidth
                                            source: viewOnceItem.viewed ? "view-hidden" : viewOnceItem.mime.startsWith("video/") ? "media-playback-start" : "view-preview"
                                            color: root.outgoing ? "white" : Style.accentText
                                            isMask: true
                                        }
                                        QQC2.Label {
                                            Layout.fillWidth: true
                                            wrapMode: Text.Wrap
                                            color: root.outgoing ? Style.outgoingText : Kirigami.Theme.textColor
                                            text: root.outgoing ? i18nc("own view-once message", "View-once media")
                                                : viewOnceItem.viewed ? i18nc("view-once media was seen", "Viewed")
                                                : viewOnceItem.mime.startsWith("image/") ? i18nc("@action:button", "View-once photo · tap to view")
                                                : viewOnceItem.mime.startsWith("video/") ? i18nc("@action:button", "View-once video · tap to play")
                                                : i18nc("@action:button", "View-once media · tap to open")
                                        }
                                    }
                                }
                            }

                            // poll
                            Loader {
                                active: !!root.poll && !root.deleted
                                visible: active
                                Layout.fillWidth: true
                                sourceComponent: PollView {
                                    poll: root.poll
                                    outgoing: root.outgoing
                                    onVote: options => root.pollVote(options)
                                    onEnd: root.pollEnd()
                                }
                            }

                            // shared contact cards
                            Repeater {
                                model: root.deleted ? [] : (root.sharedContacts || [])
                                delegate: ColumnLayout {
                                    id: card
                                    required property var modelData
                                    Layout.fillWidth: true
                                    spacing: 0
                                    RowLayout {
                                        spacing: Kirigami.Units.largeSpacing
                                        Kirigami.Icon {
                                            implicitWidth: Kirigami.Units.iconSizes.medium
                                            implicitHeight: implicitWidth
                                            source: "user-identity"
                                            color: root.outgoing ? "white" : Style.accentText
                                            isMask: true
                                        }
                                        ColumnLayout {
                                            spacing: 0
                                            QQC2.Label {
                                                text: card.modelData.name || i18nc("shared contact without name", "Contact")
                                                font.weight: Font.DemiBold
                                                color: root.outgoing ? Style.outgoingText : Kirigami.Theme.textColor
                                            }
                                            QQC2.Label {
                                                visible: text.length > 0 && text !== card.modelData.name
                                                text: card.modelData.organization || ""
                                                font.pointSize: Style.smallPt
                                                color: root.outgoing ? Style.outgoingSubtle : Style.subtle(Kirigami.Theme)
                                            }
                                        }
                                    }
                                    Repeater {
                                        model: (card.modelData.numbers || []).concat(card.modelData.emails || [])
                                        delegate: QQC2.Label {
                                            required property string modelData
                                            Layout.leftMargin: Kirigami.Units.iconSizes.medium + Kirigami.Units.largeSpacing
                                            text: modelData.startsWith("+") ? Sigmo.formatPhone(modelData) : modelData
                                            textFormat: Text.PlainText
                                            color: root.outgoing ? Style.outgoingText : Kirigami.Theme.textColor
                                            TapHandler {
                                                onLongPressed: {
                                                    Sigmo.copyToClipboard(parent.modelData);
                                                    applicationWindow().showConfirmation(i18n("Copied"));
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            // text
                            QQC2.Label {
                                id: bodyLabel
                                visible: (root.body.length > 0 && !root.poll) || root.deleted
                                Layout.fillWidth: true
                                Layout.maximumWidth: root.maxBubbleWidth - bubble.pad * 2
                                text: root.deleted ? (root.outgoing ? i18n("You deleted this message.") : i18n("This message was deleted."))
                                    : root.highlightText.length > 0 && root.body.toLowerCase().includes(root.highlightText.toLowerCase())
                                      ? Style.highlight(root.body, root.highlightText, root.outgoing ? "#ffe680" : Style.accentText)
                                      : Style.richText(root.body, root.mentions, root.styles, root.spoilersRevealed)
                                textFormat: root.deleted ? Text.PlainText : Text.StyledText
                                wrapMode: Text.Wrap
                                font.italic: root.deleted
                                // Emoji-only messages read better a bit larger.
                                font.pointSize: !root.deleted && /^(\p{Extended_Pictographic}|‍|️|\s){1,8}$/u.test(root.body)
                                                ? Kirigami.Theme.defaultFont.pointSize * 2 : Kirigami.Theme.defaultFont.pointSize
                                color: root.deleted ? Style.subtle(Kirigami.Theme) : root.coloredStory ? (root.story.foreground || "white")
                                     : root.outgoing ? Style.outgoingText : Kirigami.Theme.textColor
                                linkColor: root.outgoing || root.coloredStory ? color : Kirigami.Theme.linkColor
                                // Group invite links open in Sigmo.
                                onLinkActivated: link => {
                                    if (link.startsWith("mention:"))
                                        root.mentionClicked(link.substring(8));
                                    else if (link === "spoiler:")
                                        root.spoilersRevealed = true;
                                    else
                                        Sigmo.openLink(link);
                                }
                            }

                            // footer: edited, time, status
                            RowLayout {
                                id: footer
                                visible: !root.bare
                                Layout.alignment: Qt.AlignRight
                                spacing: Kirigami.Units.smallSpacing
                                Loader {
                                    active: (root.expiresIn || 0) > 0 && !root.deleted
                                    visible: active
                                    sourceComponent: Kirigami.Icon {
                                        source: "chronometer"
                                        implicitWidth: Math.round(Kirigami.Units.iconSizes.small * 0.75)
                                        implicitHeight: implicitWidth
                                        color: root.coloredStory ? (root.story.foreground || "white") : root.outgoing ? Style.outgoingSubtle : Style.subtle(Kirigami.Theme)
                                        isMask: true
                                        Accessible.name: i18n("Disappears %1 after it was seen", Sigmo.formatExpiry(root.expiresIn || 0))
                                    }
                                }
                                Loader {
                                    active: root.edited && !root.deleted
                                    visible: active
                                    sourceComponent: QQC2.Label {
                                        text: i18nc("message was edited", "edited")
                                        font.pointSize: Style.smallPt * 0.92
                                        color: root.coloredStory ? (root.story.foreground || "white") : root.outgoing && !root.deleted ? Style.outgoingSubtle : Style.subtle(Kirigami.Theme)
                                    }
                                }
                                QQC2.Label {
                                    text: root.timeText
                                    font.pointSize: Style.smallPt * 0.92
                                    color: root.coloredStory ? (root.story.foreground || "white") : root.outgoing && !root.deleted ? Style.outgoingSubtle : Style.subtle(Kirigami.Theme)
                                }
                                Loader {
                                    active: root.outgoing && !root.deleted
                                    visible: active
                                    sourceComponent: StatusTicks {
                                        status: root.status
                                        color: Style.outgoingSubtle
                                    }
                                }
                            }
                        }

                        // time over images and stickers without text
                        Loader {
                            active: root.bare
                            visible: active
                            anchors.right: parent.right
                            anchors.bottom: parent.bottom
                            anchors.margins: Kirigami.Units.smallSpacing * 1.5
                            sourceComponent: Rectangle {
                                implicitWidth: overlayRow.implicitWidth + Kirigami.Units.largeSpacing
                                implicitHeight: overlayRow.implicitHeight + Kirigami.Units.smallSpacing
                                radius: height / 2
                                color: Qt.rgba(0, 0, 0, 0.45)
                                RowLayout {
                                    id: overlayRow
                                    anchors.centerIn: parent
                                    spacing: Kirigami.Units.smallSpacing
                                    QQC2.Label {
                                        text: root.timeText
                                        font.pointSize: Style.smallPt * 0.92
                                        color: "white"
                                    }
                                    Loader {
                                        active: root.outgoing
                                        visible: active
                                        sourceComponent: StatusTicks {
                                            status: root.status
                                            color: "white"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // reactions, overlapping the bubble edge
                Row {
                    id: reactionRow
                    visible: !root.deleted && (root.reactions || []).length > 0
                    Layout.alignment: root.outgoing ? Qt.AlignRight : Qt.AlignLeft
                    // The pills are small; their touch area is finger-sized and overlaps the bubble edge.
                    readonly property real pillHeight: Math.round(Kirigami.Units.gridUnit * 1.4)
                    readonly property real slack: Math.max(0, (Style.touchTarget - pillHeight) / 2)
                    Layout.topMargin: -Kirigami.Units.smallSpacing - slack
                    Layout.bottomMargin: -slack
                    Layout.leftMargin: root.outgoing ? 0 : Kirigami.Units.largeSpacing
                    Layout.rightMargin: root.outgoing ? Kirigami.Units.largeSpacing : 0
                    // touch areas are wider than the pills; pull them together
                    spacing: -Kirigami.Units.smallSpacing
                    Repeater {
                        model: root.deleted ? [] : root.reactions
                        delegate: QQC2.AbstractButton {
                            id: pill
                            objectName: "reactionPill"
                            required property var modelData
                            implicitHeight: Style.touchTarget
                            implicitWidth: Math.max(Style.touchTarget, pillRow.implicitWidth + Kirigami.Units.largeSpacing)
                            enabled: !root.selecting
                            // Who reacted is shown by the menu; a tap here never changes a reaction.
                            onClicked: root.reactionsTapped()
                            onPressAndHold: root.held()
                            QQC2.ToolTip.text: (modelData.authors || []).map(a => Sigmo.displayName(a)).join(", ")
                            QQC2.ToolTip.visible: hovered && QQC2.ToolTip.text.length > 0
                            // The touch area is wider than the pill: both the pill and its content are centred
                            // in it, so they stay on top of each other.
                            padding: 0
                            background: Item {
                                Rectangle {
                                    anchors.centerIn: parent
                                    width: pillRow.implicitWidth + Kirigami.Units.largeSpacing
                                    height: reactionRow.pillHeight
                                    radius: height / 2
                                    color: pill.modelData.mine ? Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Style.accent, 0.25)
                                                               : Style.incomingBubble(Kirigami.Theme)
                                    border.width: 2
                                    border.color: Kirigami.Theme.backgroundColor
                                }
                            }
                            contentItem: Item {
                                Row {
                                    id: pillRow
                                    anchors.centerIn: parent
                                    spacing: 2
                                    leftPadding: Kirigami.Units.smallSpacing
                                    rightPadding: Kirigami.Units.smallSpacing
                                    QQC2.Label {
                                        anchors.verticalCenter: parent.verticalCenter
                                        text: pill.modelData.emoji
                                    }
                                    QQC2.Label {
                                        anchors.verticalCenter: parent.verticalCenter
                                        visible: pill.modelData.count > 1
                                        text: pill.modelData.count
                                        font.pointSize: Style.smallPt
                                        color: Style.subtle(Kirigami.Theme)
                                    }
                                }
                            }
                        }
                    }
                }
            }

            Item {
                Layout.fillWidth: true
            }
        }
    }

    // reply arrow revealed by the swipe
    Loader {
        active: swipe.offset < -Kirigami.Units.gridUnit * 0.5
        visible: active
        anchors.verticalCenter: parent.verticalCenter
        anchors.right: parent.right
        anchors.rightMargin: Kirigami.Units.largeSpacing
        sourceComponent: Kirigami.Icon {
            implicitWidth: Kirigami.Units.iconSizes.smallMedium
            implicitHeight: implicitWidth
            source: "mail-reply-sender"
            opacity: Math.min(1, -swipe.offset / swipe.threshold)
            color: swipe.offset <= -swipe.threshold ? Style.accentText : Kirigami.Theme.disabledTextColor
        }
    }

    // ---- selection: a check mark in front, and taps anywhere on the row select (links and pictures do nothing)
    Rectangle {
        id: checkMark
        visible: root.selecting && root.actionable
        x: root.sidePadding
        y: messageRow.y + (messageRow.height - height) / 2
        width: Math.round(Kirigami.Units.gridUnit * 1.3)
        height: width
        radius: width / 2
        color: root.checked ? Style.accent : "transparent"
        border.width: root.checked ? 0 : 2
        border.color: Style.subtle(Kirigami.Theme)
        Kirigami.Icon {
            anchors.centerIn: parent
            visible: root.checked
            implicitWidth: Math.round(parent.width * 0.75)
            implicitHeight: implicitWidth
            source: "checkmark"
            color: "white"
            isMask: true
        }
    }
    MouseArea {
        anchors.fill: parent
        enabled: root.selecting && root.actionable
        visible: enabled
        z: 10
        onClicked: root.tapped()
    }

    // ---- input
    TapHandler {
        id: tap
        enabled: root.actionable && !root.selecting
        acceptedButtons: Qt.LeftButton
        // A tap that stops a scrolling list only stops it.
        property bool stopsScrolling: false
        onPressedChanged: {
            if (pressed) {
                root.tapClaimed = false;
                stopsScrolling = !!root.ListView.view && root.ListView.view.moving;
            }
        }
        // A picture or name in the bubble reacts to the same tap first; their handlers run before the end of this event.
        onTapped: eventPoint => {
            if (stopsScrolling || !root.onBubble(eventPoint.position))
                return;
            Qt.callLater(() => {
                if (!root.tapClaimed)
                    root.tapped();
            });
        }
        onLongPressed: root.held()
    }
    // Right click; touch points ignore acceptedButtons, so fingers are excluded (they use the tap above).
    TapHandler {
        enabled: root.actionable
        acceptedButtons: Qt.RightButton
        acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
        onTapped: eventPoint => {
            if (root.onBubble(eventPoint.position))
                root.tapped();
        }
    }
    DragHandler {
        id: swipe
        property real offset: 0
        readonly property real threshold: Kirigami.Units.gridUnit * 3
        enabled: root.actionable && !root.selecting && !root.deleted && !root.isStory
        target: null
        xAxis.enabled: true
        yAxis.enabled: false
        // Only leftwards: rightwards swipes belong to the page navigation.
        onActiveTranslationChanged: offset = Math.max(-threshold * 1.3, Math.min(0, activeTranslation.x))
        onActiveChanged: {
            if (!active) {
                if (offset <= -threshold)
                    root.reply();
                backAnim.restart();
            }
        }
    }
    NumberAnimation {
        id: backAnim
        target: swipe
        property: "offset"
        to: 0
        duration: Kirigami.Units.shortDuration
        easing.type: Easing.OutCubic
    }
}

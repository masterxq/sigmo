// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// The menu of one message, over the dimmed chat: the message stays lit where it is, quick reactions above it, the
// actions below it (beside it when the window is too low). The actions card can show who reacted with what instead.
// Everything stays inside the window: the message moves (or is cut) when there is not enough room around it.
QQC2.Popup {
    id: root
    objectName: "messageFocus"

    // The message's delegate (MessageDelegate) and its model row data.
    property Item source: null
    property var message: ({})
    property bool canReact: false
    property list<Kirigami.Action> actions
    // The card shows the reactions instead of the actions; reactionsFirst: it was opened on them (no way back).
    property bool showingReactions: false
    property bool reactionsFirst: false
    // Emoji whose reactions are listed, "" for all.
    property string reactionFilter: ""

    // Sets or (for the own one) removes a reaction.
    signal react(string emoji)
    signal moreReactions()
    signal personClicked(string aci)

    // Where the message is in the window when the menu opens: x, y, w, h, and the top and bottom of its list.
    property var src: ({ x: 0, y: 0, w: 0, h: 0, sx: 0, viewTop: 0, viewBottom: 0 })
    // The parts as placed (see place()).
    property var geo: ({ side: false, bx: 0, by: 0, bh: 0, clipTop: 0, barX: 0, barY: 0, cardX: 0, cardY: 0, cardW: 0, cardH: 0 })

    readonly property var reactions: (message && message.reactions) || []
    readonly property bool outgoing: !!(message && message.outgoing)

    function openFor(item, msg, onReactions) {
        source = item;
        message = msg;
        reactionFilter = "";
        reactionsFirst = !!onReactions && (msg.reactions || []).length > 0;
        showingReactions = reactionsFirst;
        capture();
        open();
    }

    function capture() {
        if (!source || !parent) {
            close();
            return;
        }
        const b = source.bubbleItem;
        const r = source.focusRect();
        const p = b.mapToItem(parent, r.x, r.y);
        const view = source.ListView.view;
        const v = view ? view.mapToItem(parent, 0, 0) : Qt.point(0, 0);
        src = {
            x: p.x, y: p.y, w: r.width, h: r.height, sx: r.x,
            viewTop: v.y, viewBottom: view ? v.y + view.height : parent.height
        };
        place();
    }

    function clamp(v, lo, hi) {
        return Math.max(lo, Math.min(v, hi));
    }

    // Above each other (reactions, message, actions) where the window is high enough, else the actions beside the
    // message; the actions card scrolls and the message is cut to its visible part when even that is too little.
    function place() {
        const W = width, H = height;
        const m = Kirigami.Units.largeSpacing;
        const gap = Kirigami.Units.smallSpacing * 2;
        const s = src;
        const barW = canReact ? Math.min(bar.implicitWidth, W - 2 * m) : 0;
        const barH = canReact ? bar.implicitHeight : 0;
        const barGap = canReact ? gap : 0;
        const cardW = Math.min(Kirigami.Units.gridUnit * 16, W - 2 * m);
        const cardWant = card.implicitHeight;
        const cardMin = Math.min(cardWant, Kirigami.Units.gridUnit * 7);
        const bubbleMin = Math.min(s.h, Kirigami.Units.gridUnit * 3);
        const avail = H - 2 * m;
        // Which part of a cut message is shown: from what was visible of it in the list.
        const clipFor = bh => clamp(Math.max(s.y, s.viewTop) - s.y, 0, s.h - bh);
        const g = { side: false, cardW: cardW };

        const fitsAbove = barH + barGap + s.h + gap + cardWant <= avail;
        g.side = !fitsAbove && W - 2 * m >= s.w + gap + cardW;
        if (!g.side) {
            const rest = avail - barH - barGap - gap; // for message and card
            let ch = Math.min(cardWant, Math.max(cardMin, rest - s.h));
            let bh = Math.min(s.h, rest - ch);
            if (bh < bubbleMin) {
                bh = bubbleMin;
                ch = Math.max(0, rest - bh);
            }
            g.bh = bh;
            g.cardH = ch;
            g.clipTop = clipFor(bh);
            const total = barH + barGap + bh + gap + ch;
            const top = clamp(s.y + g.clipTop - barH - barGap, m, H - m - total);
            g.barY = top;
            g.by = top + barH + barGap;
            g.cardY = g.by + bh + gap;
            g.bx = clamp(s.x, m, W - m - s.w);
            g.barX = clamp(outgoing ? g.bx + s.w - barW : g.bx, m, W - m - barW);
            g.cardX = clamp(outgoing ? g.bx + s.w - cardW : g.bx, m, W - m - cardW);
        } else {
            const bh = Math.min(s.h, avail - barH - barGap);
            g.bh = bh;
            g.clipTop = clipFor(bh);
            const colH = barH + barGap + bh;
            const top = clamp(s.y + g.clipTop - barH - barGap, m, H - m - colH);
            g.barY = top;
            g.by = top + barH + barGap;
            if (!outgoing) {
                g.bx = clamp(s.x, m, W - m - cardW - gap - s.w);
                g.cardX = g.bx + s.w + gap;
                g.barX = clamp(g.bx, m, W - m - barW);
            } else {
                g.bx = clamp(s.x, m + cardW + gap, W - m - s.w);
                g.cardX = g.bx - gap - cardW;
                g.barX = clamp(g.bx + s.w - barW, m, W - m - barW);
            }
            // The card starts beside the message, below the reactions where they reach over it.
            const underBar = barH > 0 && g.barX < g.cardX + cardW && g.cardX < g.barX + barW;
            const minY = underBar ? g.barY + barH + barGap : m;
            g.cardH = Math.min(cardWant, H - m - minY);
            g.cardY = clamp(g.by, minY, H - m - g.cardH);
        }
        geo = g;
    }

    parent: QQC2.Overlay.overlay
    x: 0
    y: 0
    width: parent ? parent.width : 0
    height: parent ? parent.height : 0
    padding: 0
    modal: true
    dim: true
    focus: true
    closePolicy: QQC2.Popup.CloseOnEscape | QQC2.Popup.CloseOnPressOutside

    onWidthChanged: if (opened) Qt.callLater(capture)
    onHeightChanged: if (opened) Qt.callLater(capture)
    onSourceChanged: if (!source && opened) close()
    onShowingReactionsChanged: Qt.callLater(place)
    onReactionFilterChanged: Qt.callLater(place)
    onClosed: source = null

    QQC2.Overlay.modal: Rectangle {
        color: Qt.rgba(0, 0, 0, 0.55)
    }
    background: Item {}

    enter: Transition {
        NumberAnimation { property: "opacity"; from: 0; to: 1; duration: Kirigami.Units.shortDuration }
    }
    exit: Transition {
        NumberAnimation { property: "opacity"; from: 1; to: 0; duration: Kirigami.Units.shortDuration }
    }

    contentItem: Item {
        // A tap next to the card and the reactions (also on the message) closes the menu.
        MouseArea {
            objectName: "focusOutside"
            anchors.fill: parent
            onClicked: root.close()
        }

        // The message, lit.
        ShaderEffectSource {
            id: copy
            objectName: "focusBubble"
            x: root.geo.bx
            y: root.geo.by
            width: root.src.w
            height: root.geo.bh
            sourceItem: root.source ? root.source.bubbleItem : null
            sourceRect: Qt.rect(root.src.sx, root.geo.clipTop, root.src.w, root.geo.bh)
            live: true
        }

        // Quick reactions.
        Kirigami.ShadowedRectangle {
            id: bar
            objectName: "focusReactions"
            visible: root.canReact
            x: root.geo.barX
            y: root.geo.barY
            width: Math.min(implicitWidth, root.width - Kirigami.Units.largeSpacing * 2)
            implicitWidth: barRow.implicitWidth + Kirigami.Units.smallSpacing * 2
            implicitHeight: barRow.implicitHeight + Kirigami.Units.smallSpacing * 2
            radius: height / 2
            color: Kirigami.Theme.backgroundColor
            shadow.size: Kirigami.Units.gridUnit * 0.5
            shadow.color: Qt.rgba(0, 0, 0, 0.3)
            Kirigami.Theme.colorSet: Kirigami.Theme.View
            Kirigami.Theme.inherit: false

            // Between the buttons a tap does nothing.
            MouseArea {
                anchors.fill: parent
            }
            Row {
                id: barRow
                anchors.centerIn: parent
                Repeater {
                    model: Style.quickReactions
                    delegate: QQC2.AbstractButton {
                        id: quick
                        required property string modelData
                        readonly property bool mine: root.reactions.some(r => r.mine && r.emoji === modelData)
                        implicitWidth: Math.round(Kirigami.Units.gridUnit * 2.5)
                        implicitHeight: implicitWidth
                        Accessible.name: modelData
                        onClicked: {
                            root.close();
                            root.react(modelData);
                        }
                        background: Rectangle {
                            anchors.centerIn: parent
                            width: parent.width - Kirigami.Units.smallSpacing
                            height: width
                            radius: width / 2
                            color: quick.mine ? Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Style.accent, 0.3)
                                 : quick.pressed ? Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.1)
                                 : "transparent"
                        }
                        contentItem: QQC2.Label {
                            text: quick.modelData
                            horizontalAlignment: Text.AlignHCenter
                            verticalAlignment: Text.AlignVCenter
                            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.5
                        }
                    }
                }
                QQC2.ToolButton {
                    implicitWidth: Math.round(Kirigami.Units.gridUnit * 2.5)
                    implicitHeight: implicitWidth
                    icon.name: "list-add"
                    display: QQC2.AbstractButton.IconOnly
                    text: i18nc("@action:button", "More reactions")
                    onClicked: {
                        root.close();
                        root.moreReactions();
                    }
                }
            }
        }

        // Actions, or who reacted.
        Kirigami.ShadowedRectangle {
            id: card
            objectName: "focusCard"
            x: root.geo.cardX
            y: root.geo.cardY
            width: root.geo.cardW
            height: root.geo.cardH
            // (The list's height from its rows: a layout leaves out a list that has not been shown yet.)
            implicitHeight: (root.showingReactions ? reactionsHeader.implicitHeight + reactionsSeparator.implicitHeight + reactorList.implicitHeight
                                                   : actionsPart.implicitHeight) + Kirigami.Units.smallSpacing * 2
            radius: Kirigami.Units.gridUnit * 0.6
            color: Kirigami.Theme.backgroundColor
            shadow.size: Kirigami.Units.gridUnit * 0.5
            shadow.color: Qt.rgba(0, 0, 0, 0.3)
            Kirigami.Theme.colorSet: Kirigami.Theme.View
            Kirigami.Theme.inherit: false
            onImplicitHeightChanged: if (root.opened) Qt.callLater(root.place)

            MouseArea {
                anchors.fill: parent
            }

            // ---- actions
            QQC2.ScrollView {
                id: actionsScroll
                anchors.fill: parent
                anchors.topMargin: Kirigami.Units.smallSpacing
                anchors.bottomMargin: Kirigami.Units.smallSpacing
                visible: !root.showingReactions
                contentWidth: availableWidth
                QQC2.ScrollBar.horizontal.policy: QQC2.ScrollBar.AlwaysOff

                ColumnLayout {
                    id: actionsPart
                    width: actionsScroll.availableWidth
                    spacing: 0

                    // Who reacted, in short; opens the full list.
                    QQC2.ItemDelegate {
                        objectName: "focusReactionSummary"
                        Layout.fillWidth: true
                        visible: root.reactions.length > 0
                        onClicked: root.showingReactions = true
                        contentItem: RowLayout {
                            spacing: Kirigami.Units.largeSpacing
                            QQC2.Label {
                                text: root.reactions.map(r => r.emoji).join("")
                            }
                            QQC2.Label {
                                Layout.fillWidth: true
                                elide: Text.ElideRight
                                color: Style.subtle(Kirigami.Theme)
                                text: {
                                    const people = root.reactors("");
                                    const names = people.slice(0, 3).map(p => Sigmo.displayName(p.aci));
                                    return people.length > 3 ? i18nc("names, then how many more", "%1 +%2", names.join(", "), people.length - 3)
                                                             : names.join(", ");
                                }
                            }
                            Kirigami.Icon {
                                implicitWidth: Kirigami.Units.iconSizes.small
                                implicitHeight: implicitWidth
                                source: "go-next"
                            }
                        }
                    }
                    Kirigami.Separator {
                        Layout.fillWidth: true
                        visible: root.reactions.length > 0
                    }
                    Repeater {
                        model: root.actions
                        delegate: QQC2.ItemDelegate {
                            required property var modelData
                            Layout.fillWidth: true
                            visible: modelData.visible
                            action: modelData
                            onClicked: root.close()
                        }
                    }
                }
            }

            // ---- who reacted: tabs per emoji, then one row per person
            ColumnLayout {
                id: reactionsPart
                anchors.fill: parent
                anchors.topMargin: Kirigami.Units.smallSpacing
                anchors.bottomMargin: Kirigami.Units.smallSpacing
                visible: root.showingReactions
                spacing: 0

                RowLayout {
                    id: reactionsHeader
                    Layout.fillWidth: true
                    Layout.leftMargin: Kirigami.Units.smallSpacing
                    Layout.rightMargin: Kirigami.Units.smallSpacing
                    spacing: 0
                    QQC2.ToolButton {
                        visible: !root.reactionsFirst
                        implicitWidth: Style.touchTarget
                        implicitHeight: Style.touchTarget
                        icon.name: "go-previous"
                        display: QQC2.AbstractButton.IconOnly
                        text: i18nc("@action:button", "Back")
                        onClicked: root.showingReactions = false
                    }
                    Flickable {
                        Layout.fillWidth: true
                        implicitHeight: tabs.implicitHeight
                        contentWidth: tabs.implicitWidth
                        clip: true
                        boundsBehavior: Flickable.StopAtBounds
                        interactive: contentWidth > width
                        Row {
                            id: tabs
                            spacing: Kirigami.Units.smallSpacing
                            Repeater {
                                model: [""].concat(root.reactions.map(r => r.emoji))
                                delegate: QQC2.AbstractButton {
                                    id: tab
                                    required property string modelData
                                    readonly property bool current: root.reactionFilter === modelData
                                    objectName: "reactionTab"
                                    implicitHeight: Style.touchTarget
                                    implicitWidth: Math.max(Style.touchTarget, tabLabel.implicitWidth + Kirigami.Units.largeSpacing * 2)
                                    onClicked: root.reactionFilter = modelData
                                    background: Rectangle {
                                        anchors.centerIn: parent
                                        width: parent.width
                                        height: Math.round(parent.height * 0.75)
                                        radius: height / 2
                                        color: tab.current ? Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Style.accent, 0.3) : "transparent"
                                    }
                                    contentItem: QQC2.Label {
                                        id: tabLabel
                                        horizontalAlignment: Text.AlignHCenter
                                        verticalAlignment: Text.AlignVCenter
                                        text: tab.modelData === ""
                                              ? i18nc("all reactions, %1 how many", "All %1", root.reactors("").length)
                                              : i18nc("%1 emoji, %2 how many", "%1 %2", tab.modelData, root.reactors(tab.modelData).length)
                                    }
                                }
                            }
                        }
                    }
                }
                Kirigami.Separator {
                    id: reactionsSeparator
                    Layout.fillWidth: true
                }
                ListView {
                    id: reactorList
                    objectName: "reactorList"
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    // From the rows' count: the list builds rows only once it has a height.
                    readonly property real rowHeight: Math.round(Kirigami.Units.gridUnit * 2.8)
                    implicitHeight: count * rowHeight
                    clip: true
                    boundsBehavior: Flickable.StopAtBounds
                    interactive: contentHeight > height
                    model: root.showingReactions ? root.reactors(root.reactionFilter) : []
                    QQC2.ScrollBar.vertical: QQC2.ScrollBar {}
                    delegate: QQC2.ItemDelegate {
                        id: reactor
                        required property var modelData
                        readonly property bool own: reactor.modelData.aci === Sigmo.aci
                        width: ListView.view.width
                        height: reactorList.rowHeight
                        onClicked: {
                            root.close();
                            if (own)
                                root.react(modelData.emoji);
                            else
                                root.personClicked(modelData.aci);
                        }
                        contentItem: RowLayout {
                            spacing: Kirigami.Units.largeSpacing
                            ThreadAvatar {
                                Layout.preferredWidth: Math.round(Kirigami.Units.gridUnit * 1.8)
                                Layout.preferredHeight: Layout.preferredWidth
                                key: "c:" + reactor.modelData.aci
                                path: Sigmo.contactAvatar(reactor.modelData.aci, "")
                                name: Sigmo.contactName(reactor.modelData.aci)
                            }
                            ColumnLayout {
                                Layout.fillWidth: true
                                spacing: 0
                                QQC2.Label {
                                    Layout.fillWidth: true
                                    elide: Text.ElideRight
                                    text: Sigmo.displayName(reactor.modelData.aci)
                                }
                                QQC2.Label {
                                    Layout.fillWidth: true
                                    visible: reactor.own
                                    elide: Text.ElideRight
                                    font.pointSize: Style.smallPt
                                    color: Style.subtle(Kirigami.Theme)
                                    text: i18nc("own reaction in the list of who reacted", "Tap to remove")
                                }
                            }
                            QQC2.Label {
                                text: reactor.modelData.emoji
                                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.3
                            }
                        }
                    }
                }
            }
        }
    }

    // Who reacted with emoji ("" for any), own reaction first: [{aci, emoji}].
    function reactors(emoji) {
        const out = [];
        for (const r of reactions) {
            if (emoji !== "" && r.emoji !== emoji)
                continue;
            for (const aci of (r.authors || []))
                out.push({ aci: aci, emoji: r.emoji });
        }
        return out.filter(p => p.aci === Sigmo.aci).concat(out.filter(p => p.aci !== Sigmo.aci));
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// One row of the chat list: picture, name, time, last message (or typing/draft), unread count, mute state.
QQC2.ItemDelegate {
    id: root

    required property int index
    required property string threadId
    required property string kind
    required property string title
    required property string avatar
    required property string lastSnippet
    required property string lastAuthor
    required property string timeText
    required property int unread
    required property bool muted
    required property string draft
    required property var typing
    required property bool blocked
    required property bool hasLeft
    // Delivery state of our own last message (empty for others' messages).
    required property string lastStatus
    // The call when the last entry is one (message.call), else null.
    required property var lastCall

    property bool current: false
    // Search text to mark in the snippet (a message hit in the search).
    property string highlight

    signal longPressed()

    width: ListView.view ? ListView.view.width : implicitWidth
    implicitHeight: Math.round(Kirigami.Units.gridUnit * 4)
    leftPadding: Kirigami.Units.largeSpacing
    rightPadding: Kirigami.Units.largeSpacing
    highlighted: current

    background: Rectangle {
        color: root.current ? Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Kirigami.Theme.highlightColor, 0.18)
             : root.pressed ? Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.08)
             : root.hovered ? Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.04)
             : "transparent"
    }

    // Right click opens the menu. Touch points ignore acceptedButtons, so fingers must be excluded here or every tap
    // would open the menu as well.
    TapHandler {
        acceptedButtons: Qt.RightButton
        acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
        onTapped: root.longPressed()
    }
    onPressAndHold: longPressed()

    contentItem: RowLayout {
        spacing: Kirigami.Units.largeSpacing

        ThreadAvatar {
            key: root.threadId
            path: root.avatar
            name: root.title
            Layout.preferredWidth: Math.round(Kirigami.Units.gridUnit * 2.8)
            Layout.preferredHeight: Layout.preferredWidth
        }

        ColumnLayout {
            Layout.fillWidth: true
            spacing: Math.round(Kirigami.Units.smallSpacing / 2)

            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing
                QQC2.Label {
                    Layout.fillWidth: true
                    text: root.title
                    font.weight: root.unread > 0 ? Font.Bold : Font.DemiBold
                    elide: Text.ElideRight
                    maximumLineCount: 1
                }
                Kirigami.Icon {
                    visible: root.muted
                    source: "notifications-disabled"
                    implicitWidth: Kirigami.Units.iconSizes.small
                    implicitHeight: implicitWidth
                    color: Kirigami.Theme.disabledTextColor
                }
                QQC2.Label {
                    text: root.timeText
                    font.pointSize: Style.smallPt
                    color: root.unread > 0 && !root.muted ? Style.accentText : Kirigami.Theme.disabledTextColor
                    font.weight: root.unread > 0 ? Font.DemiBold : Font.Normal
                }
            }

            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing
                readonly property bool showStatus: root.typing.length === 0 && !root.blocked && root.draft.length === 0
                // Our last message did not go out: a warning instead of the ticks.
                Kirigami.Icon {
                    visible: parent.showStatus && root.lastStatus === "failed"
                    source: "dialog-warning"
                    color: Kirigami.Theme.negativeTextColor
                    implicitWidth: Kirigami.Units.iconSizes.small
                    implicitHeight: implicitWidth
                    Accessible.name: i18nc("chat list, the last message", "Not sent")
                }
                StatusTicks {
                    visible: parent.showStatus && root.lastStatus.length > 0 && root.lastStatus !== "failed"
                    status: root.lastStatus
                    color: root.lastStatus === "read" ? Style.accentText : Kirigami.Theme.disabledTextColor
                }
                QQC2.Label {
                    id: snippet
                    Layout.fillWidth: true
                    textFormat: Text.StyledText
                    elide: Text.ElideRight
                    maximumLineCount: 1
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.95
                    color: root.typing.length > 0 ? Style.accentText : Kirigami.Theme.disabledTextColor
                    font.italic: root.typing.length > 0
                    text: {
                        if (root.typing.length > 0)
                            return root.kind === "group" ? i18nc("%1 is a name", "%1 is typing…", root.typing[0]) : i18n("typing…");
                        if (root.blocked)
                            return i18n("Blocked");
                        if (root.draft.length > 0)
                            return "<font color=\"" + Kirigami.Theme.negativeTextColor + "\">" + i18nc("chat list, unsent text", "Draft:") + "</font> "
                                   + Style.linkify(root.draft).replace(/<[^>]*>/g, " ");
                        if (root.lastCall) {
                            const text = Style.callText(root.lastCall).replace(/&/g, "&amp;").replace(/</g, "&lt;");
                            const missed = root.lastCall.direction === "incoming" && (root.lastCall.outcome === "missed" || root.lastCall.outcome === "busy");
                            return missed ? "<font color=\"" + Kirigami.Theme.negativeTextColor + "\">" + text + "</font>" : text;
                        }
                        const failed = root.lastStatus === "failed"
                            ? "<font color=\"" + Kirigami.Theme.negativeTextColor + "\">" + i18nc("chat list, the last message", "Not sent:") + "</font> " : "";
                        const body = failed + (root.highlight.length > 0 ? Style.highlight(root.lastSnippet.replace(/\n/g, " "), root.highlight, Kirigami.Theme.textColor)
                                                               : root.lastSnippet.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/\n/g, " "));
                        if (root.kind === "group" && root.lastAuthor.length > 0)
                            return "<b>" + root.lastAuthor.replace(/</g, "&lt;") + ":</b> " + body;
                        return body;
                    }
                }
                UnreadBadge {
                    count: root.unread
                    muted: root.muted
                }
            }
        }
    }
}

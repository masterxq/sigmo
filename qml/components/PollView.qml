// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// A poll inside a message bubble: question, options with their votes, our choice. Tapping an option votes (single
// choice: tapping the chosen one again withdraws the vote); the author can end an open poll.
ColumnLayout {
    id: root

    // {question, multiple, ended, options: [{text, votes, voters, mine}], voters} from the core
    required property var poll
    property bool outgoing: false
    property bool canVote: true
    readonly property var options: (poll && poll.options) || []
    readonly property int maxVotes: Math.max(1, ...options.map(o => o.votes || 0))

    signal vote(var options)
    signal end()

    spacing: Kirigami.Units.smallSpacing

    function choose(i) {
        if (poll.ended || !canVote)
            return;
        const mine = options.map((o, k) => o.mine ? k : -1).filter(k => k >= 0);
        let next;
        if (poll.multiple)
            next = mine.includes(i) ? mine.filter(k => k !== i) : mine.concat([i]).sort((a, b) => a - b);
        else
            next = mine.includes(i) ? [] : [i];
        vote(next);
    }

    readonly property color textColor: outgoing ? Style.outgoingText : Kirigami.Theme.textColor
    readonly property color subtleColor: outgoing ? Style.outgoingSubtle : Style.subtle(Kirigami.Theme)

    QQC2.Label {
        Layout.fillWidth: true
        text: root.poll.ended ? i18nc("poll header", "📊 Poll · ended")
            : root.poll.multiple ? i18nc("poll header", "📊 Poll · choose one or more")
            : i18nc("poll header", "📊 Poll · choose one")
        font.pointSize: Style.smallPt
        color: root.subtleColor
    }
    QQC2.Label {
        Layout.fillWidth: true
        Layout.minimumWidth: Kirigami.Units.gridUnit * 10
        text: root.poll.question || ""
        wrapMode: Text.Wrap
        font.weight: Font.DemiBold
        color: root.textColor
    }

    Repeater {
        model: root.options
        delegate: QQC2.AbstractButton {
            id: option
            required property var modelData
            required property int index
            Layout.fillWidth: true
            implicitHeight: Math.max(Style.touchTarget, optionColumn.implicitHeight + Kirigami.Units.smallSpacing * 2)
            enabled: !root.poll.ended && root.canVote
            Accessible.name: modelData.text
            Accessible.checked: !!modelData.mine
            onClicked: root.choose(index)
            contentItem: ColumnLayout {
                id: optionColumn
                spacing: Kirigami.Units.smallSpacing
                RowLayout {
                    spacing: Kirigami.Units.smallSpacing
                    QQC2.Label {
                        visible: !root.poll.ended
                        text: root.poll.multiple ? (option.modelData.mine ? "☑" : "☐") : (option.modelData.mine ? "◉" : "○")
                        color: option.modelData.mine ? (root.outgoing ? "white" : Style.accent) : root.subtleColor
                    }
                    QQC2.Label {
                        Layout.fillWidth: true
                        text: option.modelData.text
                        wrapMode: Text.Wrap
                        font.weight: option.modelData.mine ? Font.DemiBold : Font.Normal
                        color: root.textColor
                    }
                    QQC2.Label {
                        text: option.modelData.votes || 0
                        font.pointSize: Style.smallPt
                        color: root.subtleColor
                        QQC2.ToolTip.text: (option.modelData.voters || []).map(a => Sigmo.displayName(a)).join(", ")
                        QQC2.ToolTip.visible: hoverArea.hovered && QQC2.ToolTip.text.length > 0
                        HoverHandler {
                            id: hoverArea
                        }
                    }
                }
                Rectangle {
                    Layout.fillWidth: true
                    implicitHeight: Math.round(Kirigami.Units.smallSpacing * 1.2)
                    radius: height / 2
                    color: root.outgoing ? Qt.rgba(1, 1, 1, 0.25) : Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.12)
                    Rectangle {
                        width: parent.width * (option.modelData.votes || 0) / root.maxVotes
                        height: parent.height
                        radius: parent.radius
                        color: root.outgoing ? "white" : Style.accent
                    }
                }
            }
        }
    }

    RowLayout {
        Layout.fillWidth: true
        QQC2.Label {
            Layout.fillWidth: true
            text: i18np("%1 vote", "%1 votes", root.poll.voters || 0)
            font.pointSize: Style.smallPt
            color: root.subtleColor
        }
        QQC2.Button {
            visible: root.outgoing && !root.poll.ended && root.canVote
            flat: true
            text: i18nc("@action:button", "End poll")
            onClicked: root.end()
            contentItem: QQC2.Label {
                text: parent.text
                font.weight: Font.DemiBold
                color: root.textColor
                horizontalAlignment: Text.AlignHCenter
                verticalAlignment: Text.AlignVCenter
            }
        }
    }
}

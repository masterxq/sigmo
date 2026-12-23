// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// A poll inside a message bubble: question, options with their votes, our choice. Tapping an option votes (single
// choice: tapping the chosen one again withdraws the vote); the author can end an open poll. Who voted for what
// shows a list (also after the end: the final results).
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
        text: root.poll.ended ? i18nc("poll header", "📊 Poll · final results")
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
                        color: option.modelData.mine ? (root.outgoing ? "white" : Style.accentText) : root.subtleColor
                    }
                    QQC2.Label {
                        Layout.fillWidth: true
                        text: option.modelData.text
                        wrapMode: Text.Wrap
                        font.weight: option.modelData.mine ? Font.DemiBold : Font.Normal
                        color: root.textColor
                    }
                    QQC2.Label {
                        visible: root.poll.ended && !!option.modelData.mine
                        text: "✓"
                        font.pointSize: Style.smallPt
                        color: root.textColor
                        Accessible.name: i18nc("poll option", "Your vote")
                    }
                    QQC2.Label {
                        text: option.modelData.votes || 0
                        font.pointSize: Style.smallPt
                        color: root.subtleColor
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
                        color: root.outgoing ? "white" : Style.accentText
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
            visible: (root.poll.voters || 0) > 0
            flat: true
            focusPolicy: Qt.TabFocus
            text: root.poll.ended ? i18nc("@action:button", "View results") : i18nc("@action:button", "View votes")
            onClicked: votesDialog.open()
            contentItem: QQC2.Label {
                text: parent.text
                font.weight: Font.DemiBold
                color: root.textColor
                horizontalAlignment: Text.AlignHCenter
                verticalAlignment: Text.AlignVCenter
            }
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

    // Who voted for what.
    Kirigami.Dialog {
        id: votesDialog
        title: root.poll.ended ? i18nc("@title:dialog", "Poll results") : i18nc("@title:dialog", "Votes")
        preferredWidth: Kirigami.Units.gridUnit * 20
        padding: Kirigami.Units.largeSpacing
        standardButtons: Kirigami.Dialog.Close

        ColumnLayout {
            spacing: Kirigami.Units.largeSpacing
            QQC2.Label {
                Layout.fillWidth: true
                text: root.poll.question || ""
                wrapMode: Text.Wrap
                font.weight: Font.DemiBold
            }
            Repeater {
                model: root.options
                delegate: ColumnLayout {
                    id: result
                    required property var modelData
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
                    RowLayout {
                        Layout.fillWidth: true
                        QQC2.Label {
                            Layout.fillWidth: true
                            text: result.modelData.text
                            wrapMode: Text.Wrap
                            font.weight: Font.DemiBold
                        }
                        QQC2.Label {
                            text: i18np("%1 vote", "%1 votes", result.modelData.votes || 0)
                            color: Kirigami.Theme.disabledTextColor
                        }
                    }
                    Repeater {
                        model: result.modelData.voters || []
                        delegate: RowLayout {
                            id: voter
                            required property string modelData
                            Layout.fillWidth: true
                            spacing: Kirigami.Units.largeSpacing
                            ThreadAvatar {
                                Layout.preferredWidth: Math.round(Kirigami.Units.gridUnit * 1.6)
                                Layout.preferredHeight: Layout.preferredWidth
                                key: "c:" + voter.modelData
                                path: Sigmo.contactAvatar(voter.modelData, "")
                                name: Sigmo.displayName(voter.modelData)
                            }
                            QQC2.Label {
                                Layout.fillWidth: true
                                text: voter.modelData === Sigmo.aci ? i18nc("poll voter is the user", "You") : Sigmo.displayName(voter.modelData)
                                elide: Text.ElideRight
                            }
                        }
                    }
                    Kirigami.Separator {
                        Layout.fillWidth: true
                    }
                }
            }
        }
    }
}

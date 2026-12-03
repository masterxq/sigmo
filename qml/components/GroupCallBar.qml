// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// Above the messages of a group: a call runs in the group and this device is not in it. How many are in it, and
// "Join" (also a tap on the bar); a full call cannot be joined.
QQC2.ItemDelegate {
    id: root

    // thread.group_call: {call_id, count, acis, creator, full, joined} or null.
    property var groupCall: null
    // This device can call in the chat.
    property bool canJoin: true

    // Whether the bar has something to say (also while a parent is hidden).
    readonly property bool wanted: !!groupCall && !groupCall.joined && groupCall.count > 0

    signal join()

    visible: wanted
    enabled: canJoin && !!groupCall && !groupCall.full
    focusPolicy: Qt.TabFocus
    text: !groupCall ? "" : groupCall.full ? i18nc("@info group call", "The call is full")
                                           : i18ncp("@info group call, people in it", "Call in progress · %1 person", "Call in progress · %1 people", groupCall.count)
    Accessible.name: text
    onClicked: root.join()

    contentItem: RowLayout {
        spacing: Kirigami.Units.largeSpacing
        Kirigami.Icon {
            implicitWidth: Kirigami.Units.iconSizes.small
            implicitHeight: implicitWidth
            source: "call-start"
            color: Kirigami.Theme.positiveTextColor
        }
        QQC2.Label {
            Layout.fillWidth: true
            text: root.text
            elide: Text.ElideRight
            font.pointSize: Style.smallPt
        }
        QQC2.Button {
            objectName: "joinGroupCallButton"
            implicitHeight: Style.touchTarget
            enabled: root.enabled
            text: i18nc("@action:button join the group call", "Join")
            icon.name: "call-start"
            onClicked: root.join()
        }
    }
}

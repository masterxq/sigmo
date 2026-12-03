// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// "Call in progress" above the chat list while the call page is not shown: who, how long; a tap goes back to the
// call, the button ends it.
QQC2.AbstractButton {
    id: root

    readonly property var call: Sigmo.call
    property real now: Date.now()

    implicitHeight: Math.max(row.implicitHeight, Style.touchTarget)
    Accessible.name: text
    text: i18nc("@action:button", "Back to the call with %1", call.peer.title || "")

    Timer {
        running: root.visible && root.call.connectedAt > 0
        interval: 1000
        repeat: true
        triggeredOnStart: true
        onTriggered: root.now = Date.now()
    }

    background: Rectangle {
        color: root.pressed ? Qt.darker(Kirigami.Theme.positiveTextColor, 1.2) : Kirigami.Theme.positiveTextColor
    }
    contentItem: RowLayout {
        id: row
        spacing: Kirigami.Units.largeSpacing
        Kirigami.Icon {
            Layout.leftMargin: Kirigami.Units.largeSpacing
            source: root.call.video ? "camera-video-symbolic" : "call-start-symbolic"
            color: "white"
            implicitWidth: Kirigami.Units.iconSizes.small
            implicitHeight: implicitWidth
        }
        QQC2.Label {
            Layout.fillWidth: true
            color: "white"
            elide: Text.ElideRight
            text: {
                const who = root.call.peer.title || "";
                if (root.call.connectedAt > 0 && root.call.state !== "ended")
                    return i18nc("call bar: name · duration", "%1 · %2", who, Style.formatDuration(root.now - root.call.connectedAt));
                return i18nc("call bar: name · state", "%1 · %2", who, root.call.stateText);
            }
        }
        QQC2.AbstractButton {
            objectName: "callBarHangup"
            implicitWidth: Style.touchTarget
            implicitHeight: Style.touchTarget
            text: root.call.state === "incoming" ? i18nc("@action:button turn the call down", "Decline")
                                                 : i18nc("@action:button end the call", "End")
            Accessible.name: text
            onClicked: root.call.state === "incoming" ? root.call.decline() : root.call.hangup()
            contentItem: Item {
                Rectangle {
                    anchors.centerIn: parent
                    width: Math.round(parent.width * 0.75)
                    height: width
                    radius: width / 2
                    color: Kirigami.Theme.negativeTextColor
                    Kirigami.Icon {
                        anchors.centerIn: parent
                        source: "call-start-symbolic"
                        rotation: 135
                        color: "white"
                        implicitWidth: Kirigami.Units.iconSizes.small
                        implicitHeight: implicitWidth
                    }
                }
            }
        }
    }
}

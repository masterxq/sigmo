// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// Voice message button of the composer, in the place of the send button while there is nothing to send (as in
// Signal). Hold it to record and release to send; slide left to throw the recording away, slide up to go on without
// holding. A tap (or Space/Enter) also records without holding; the bar then offers to delete or send. While
// recording, the bar with the elapsed time takes the width of the composer row.
RowLayout {
    id: root

    readonly property bool active: recorder.active
    // Recording goes on without a finger on the button.
    property bool locked: false
    // How far the finger has moved left while holding (<= 0); the hint follows it.
    property real slide: 0
    readonly property real cancelDistance: Kirigami.Units.gridUnit * 5
    readonly property real lockDistance: Kirigami.Units.gridUnit * 3
    // A press shorter than this is a tap.
    readonly property int tapMs: 300

    // A finished recording to send.
    signal recorded(string path)

    function cancel() {
        recorder.cancel();
    }
    function startWithoutHolding() {
        if (recorder.active)
            return;
        recorder.start();
        root.locked = recorder.active;
    }

    spacing: Kirigami.Units.smallSpacing

    VoiceRecorder {
        id: recorder
        onActiveChanged: {
            if (!active) {
                root.locked = false;
                root.slide = 0;
                area.holding = false;
            }
        }
        onFinished: path => root.recorded(path)
        onTooShort: applicationWindow().showPassiveNotification(i18n("The voice message was too short."))
        onFailed: message => applicationWindow().showPassiveNotification(message)
    }

    QQC2.ToolButton {
        objectName: "voiceDeleteButton"
        visible: root.active && root.locked
        Layout.alignment: Qt.AlignBottom
        implicitWidth: Style.touchTarget
        implicitHeight: Style.touchTarget
        focusPolicy: Qt.TabFocus
        icon.name: "edit-delete"
        display: QQC2.AbstractButton.IconOnly
        text: i18nc("@action:button", "Delete recording")
        onClicked: recorder.cancel()
    }

    Rectangle {
        visible: root.active
        Layout.alignment: Qt.AlignVCenter
        Layout.leftMargin: root.locked ? 0 : Kirigami.Units.largeSpacing
        implicitWidth: Math.round(Kirigami.Units.gridUnit * 0.6)
        implicitHeight: implicitWidth
        radius: width / 2
        color: Kirigami.Theme.negativeTextColor
        SequentialAnimation on opacity {
            running: root.active
            loops: Animation.Infinite
            NumberAnimation { to: 0.2; duration: 600 }
            NumberAnimation { to: 1; duration: 600 }
        }
    }

    QQC2.Label {
        objectName: "voiceDuration"
        visible: root.active
        Layout.alignment: Qt.AlignVCenter
        font.features: { "tnum": 1 }
        text: Style.formatDuration(Math.floor(recorder.duration / 1000) * 1000)
    }

    QQC2.Label {
        visible: root.active && !root.locked
        Layout.fillWidth: true
        Layout.alignment: Qt.AlignVCenter
        horizontalAlignment: Text.AlignHCenter
        elide: Text.ElideRight
        color: Kirigami.Theme.disabledTextColor
        opacity: Math.max(0.3, 1 + root.slide / root.cancelDistance)
        text: i18nc("@info while recording a voice message", "‹ Slide to cancel")
        transform: Translate { x: root.slide }
    }

    Item {
        visible: root.active && root.locked
        Layout.fillWidth: true
    }

    QQC2.AbstractButton {
        id: micButton
        objectName: "voiceButton"
        visible: !root.locked
        Layout.alignment: Qt.AlignBottom
        implicitWidth: Style.touchTarget
        implicitHeight: Style.touchTarget
        focusPolicy: Qt.TabFocus
        text: i18nc("@action:button", "Voice message")
        Accessible.name: text
        Accessible.description: i18nc("@info:tooltip", "Hold to record, release to send. Tap to record without holding.")
        QQC2.ToolTip.text: Accessible.description
        QQC2.ToolTip.visible: hovered && !root.active
        // Pointer input goes to the area below; this is the keyboard: record without holding.
        onClicked: root.startWithoutHolding()
        background: Rectangle {
            radius: width / 2
            color: area.holding ? Kirigami.Theme.negativeTextColor
                 : area.pressed ? Kirigami.ColorUtils.linearInterpolation(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.12)
                 : "transparent"
            scale: area.holding ? 1.15 : 1
            Behavior on scale { NumberAnimation { duration: Kirigami.Units.shortDuration } }
        }
        contentItem: Item {
            Kirigami.Icon {
                anchors.centerIn: parent
                implicitWidth: Kirigami.Units.iconSizes.smallMedium
                implicitHeight: implicitWidth
                source: "audio-input-microphone"
                color: area.holding ? Style.textOnAccent : Kirigami.Theme.textColor
                isMask: true
            }
        }

        // Slide up to keep recording without holding.
        Kirigami.Icon {
            visible: area.holding
            anchors.bottom: parent.top
            anchors.bottomMargin: Kirigami.Units.largeSpacing
            anchors.horizontalCenter: parent.horizontalCenter
            implicitWidth: Kirigami.Units.iconSizes.small
            implicitHeight: implicitWidth
            source: "object-locked"
            color: Kirigami.Theme.disabledTextColor
            isMask: true
        }

        MouseArea {
            id: area
            anchors.fill: parent
            preventStealing: true
            property bool holding: false
            property point origin
            property double pressedAt: 0

            // The finger in window coordinates: recording hides the text field, on a phone the keyboard closes and
            // the button moves under the resting finger, which must not count as sliding.
            function scenePoint(mouse) {
                return mapToItem(null, mouse.x, mouse.y);
            }

            onPressed: mouse => {
                origin = scenePoint(mouse);
                recorder.start();
                // Measured from the running recording: the first start in a process blocks for the audio device
                // setup (about 250 ms on a phone), and a release queued meanwhile must stay a tap.
                pressedAt = Date.now();
                holding = recorder.active;
            }
            onPositionChanged: mouse => {
                if (!holding)
                    return;
                const p = scenePoint(mouse);
                const dx = p.x - origin.x;
                const dy = p.y - origin.y;
                root.slide = Math.min(0, dx);
                if (dx < -root.cancelDistance) {
                    holding = false;
                    recorder.cancel();
                } else if (dy < -root.lockDistance) {
                    holding = false;
                    root.slide = 0;
                    root.locked = true;
                }
            }
            onReleased: {
                if (!holding)
                    return;
                holding = false;
                root.slide = 0;
                if (Date.now() - pressedAt < root.tapMs)
                    root.locked = true;
                else
                    recorder.finish();
            }
            onCanceled: {
                if (holding) {
                    holding = false;
                    recorder.cancel();
                }
            }
        }
    }

    QQC2.AbstractButton {
        id: sendRecording
        objectName: "voiceSendButton"
        visible: root.locked
        Layout.alignment: Qt.AlignBottom
        implicitWidth: Style.touchTarget
        implicitHeight: Style.touchTarget
        focusPolicy: Qt.TabFocus
        text: i18nc("@action:button", "Send voice message")
        Accessible.name: text
        onClicked: recorder.finish()
        background: Rectangle {
            radius: width / 2
            color: sendRecording.pressed ? Style.accentPressed : Style.accent
        }
        contentItem: Item {
            Kirigami.Icon {
                anchors.centerIn: parent
                implicitWidth: Kirigami.Units.iconSizes.smallMedium
                implicitHeight: implicitWidth
                source: "document-send"
                color: Style.textOnAccent
                isMask: true
            }
        }
    }
}

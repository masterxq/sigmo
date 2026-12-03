// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import QtMultimedia
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// The call (Sigmo.call) over the whole window: who, its state or duration, and the controls. While it rings here,
// "Decline" and "Accept" (for a video call also "Without video"). In a video call the picture of the other side
// fills the page and the own camera is a small picture in a corner. Back (button, system back) leaves the page,
// the call goes on; the chat list then shows a bar that leads back here. An ended call says how it ended and closes.
Kirigami.Page {
    id: page

    readonly property var call: Sigmo.call
    readonly property bool ringing: call.state === "incoming"
    readonly property bool ended: call.state === "ended"
    readonly property bool showRemoteVideo: call.video && call.remoteVideo && !ended
    property real now: Date.now()

    // Closes the page (Main).
    signal done()

    title: call.peer.title || ""
    padding: 0
    Kirigami.Theme.colorSet: Kirigami.Theme.Complementary
    Kirigami.Theme.inherit: false

    Timer {
        running: page.call.connectedAt > 0 && !page.ended
        interval: 1000
        repeat: true
        triggeredOnStart: true
        onTriggered: page.now = Date.now()
    }
    // An ended call stays on screen briefly, saying how it ended.
    Timer {
        running: page.ended
        interval: 2000
        onTriggered: page.done()
    }

    Rectangle {
        anchors.fill: parent
        gradient: Gradient {
            GradientStop { position: 0; color: Qt.darker(Sigmo.avatarColor(page.call.thread), 2.2) }
            GradientStop { position: 1; color: "#101418" }
        }
    }

    // ---- the other side's picture
    VideoOutput {
        id: remoteVideo
        objectName: "remoteVideo"
        anchors.fill: parent
        visible: page.showRemoteVideo
        fillMode: VideoOutput.PreserveAspectCrop
    }
    Binding {
        target: page.call
        property: "remoteVideoSink"
        value: remoteVideo.videoSink
    }

    // ---- who and how long
    ColumnLayout {
        id: info
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.top: parent.top
        anchors.topMargin: page.showRemoteVideo ? Kirigami.Units.gridUnit * 2 : Math.round(parent.height * 0.12)
        width: parent.width - Kirigami.Units.gridUnit * 2
        spacing: Kirigami.Units.largeSpacing

        ThreadAvatar {
            visible: !page.showRemoteVideo
            Layout.alignment: Qt.AlignHCenter
            Layout.preferredWidth: Math.round(Kirigami.Units.gridUnit * 7)
            Layout.preferredHeight: Layout.preferredWidth
            key: page.call.thread
            path: page.call.peer.avatar || ""
            name: page.call.peer.title || ""
        }
        Kirigami.Heading {
            Layout.fillWidth: true
            horizontalAlignment: Text.AlignHCenter
            level: 1
            color: "white"
            wrapMode: Text.Wrap
            maximumLineCount: 2
            elide: Text.ElideRight
            text: page.call.peer.title || ""
        }
        QQC2.Label {
            objectName: "callState"
            Layout.fillWidth: true
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.Wrap
            color: Qt.rgba(1, 1, 1, 0.85)
            text: {
                if (page.call.stateText.length > 0 || page.call.connectedAt <= 0)
                    return page.call.stateText;
                const parts = [Style.formatDuration(page.now - page.call.connectedAt)];
                if (!page.call.remoteAudio)
                    parts.push(i18nc("the other side turned off their microphone", "muted"));
                return parts.join(" · ");
            }
        }
    }

    // ---- own camera, small
    Rectangle {
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.margins: Kirigami.Units.largeSpacing
        anchors.topMargin: backButton.height + Kirigami.Units.largeSpacing * 2
        width: Math.round(Math.min(parent.width, parent.height) * 0.28)
        height: Math.round(width * 4 / 3)
        radius: Kirigami.Units.largeSpacing
        color: "black"
        clip: true
        visible: page.call.localVideo && !page.ended
        VideoOutput {
            id: localVideo
            objectName: "localVideo"
            anchors.fill: parent
            fillMode: VideoOutput.PreserveAspectCrop
            // The front camera shows a mirror image, as in a mirror.
            transform: Scale {
                origin.x: localVideo.width / 2
                xScale: page.call.frontCamera ? -1 : 1
            }
        }
    }
    Binding {
        target: page.call
        property: "localVideoSink"
        value: localVideo.videoSink
    }

    // Back to the chats; the call goes on.
    QQC2.ToolButton {
        id: backButton
        objectName: "callPageBack"
        anchors.left: parent.left
        anchors.top: parent.top
        anchors.margins: Kirigami.Units.smallSpacing
        implicitWidth: Style.touchTarget
        implicitHeight: Style.touchTarget
        icon.name: "go-down-symbolic"
        icon.color: "white"
        display: QQC2.AbstractButton.IconOnly
        text: i18nc("@action:button leave the call page, the call goes on", "Back to chats")
        onClicked: page.done()
    }

    // ---- controls
    RowLayout {
        id: incomingControls
        visible: page.ringing
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.bottom: parent.bottom
        anchors.bottomMargin: Kirigami.Units.gridUnit * 2
        spacing: Kirigami.Units.gridUnit * 2.5

        CallButton {
            objectName: "declineButton"
            icon.name: "call-start-symbolic"
            iconRotation: 135
            text: i18nc("@action:button turn the call down", "Decline")
            color: Kirigami.Theme.negativeTextColor
            iconColor: "white"
            onClicked: page.call.decline()
        }
        CallButton {
            objectName: "acceptAudioButton"
            visible: page.call.video
            icon.name: "call-start-symbolic"
            text: i18nc("@action:button take a video call with the camera off", "Without video")
            onClicked: page.call.accept(false)
        }
        CallButton {
            objectName: "acceptButton"
            icon.name: page.call.video && page.call.cameraAvailable ? "camera-video-symbolic" : "call-start-symbolic"
            text: i18nc("@action:button take the call", "Accept")
            color: Kirigami.Theme.positiveTextColor
            iconColor: "white"
            onClicked: page.call.accept(page.call.video && page.call.cameraAvailable)
        }
    }

    RowLayout {
        id: callControls
        visible: !page.ringing && !page.ended
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.bottom: parent.bottom
        anchors.bottomMargin: Kirigami.Units.gridUnit * 2
        spacing: Kirigami.Units.gridUnit

        CallButton {
            objectName: "micButton"
            checkable: true
            checked: !page.call.mic
            icon.name: page.call.mic ? "audio-input-microphone-symbolic" : "microphone-sensitivity-muted-symbolic"
            text: page.call.mic ? i18nc("@action:button turn the own microphone off", "Mute")
                                : i18nc("@action:button turn the own microphone on", "Unmute")
            onClicked: page.call.setMic(!page.call.mic)
        }
        CallButton {
            objectName: "cameraButton"
            checkable: true
            checked: page.call.localVideo
            enabled: page.call.cameraAvailable
            icon.name: page.call.localVideo ? "camera-video-symbolic" : "video-off-symbolic"
            text: page.call.localVideo ? i18nc("@action:button turn the own camera off", "Camera off")
                                       : i18nc("@action:button turn the own camera on", "Camera on")
            onClicked: page.call.setLocalVideo(!page.call.localVideo)
        }
        CallButton {
            objectName: "switchCameraButton"
            visible: page.call.localVideo && page.call.cameraCount > 1
            icon.name: "exchange-positions-clockwise-symbolic"
            text: i18nc("@action:button front or back camera", "Switch")
            onClicked: page.call.switchCamera()
        }
        CallButton {
            objectName: "hangupButton"
            icon.name: "call-start-symbolic"
            iconRotation: 135
            text: i18nc("@action:button end the call", "End")
            color: Kirigami.Theme.negativeTextColor
            iconColor: "white"
            onClicked: page.call.hangup()
        }
    }
}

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
// fills the page and the own camera is a small picture in a corner. A group call shows its devices as tiles
// (CallTile) once others are in it; their sizes go to the SFU. Back (button, system back) leaves the page, the call
// goes on; the chat list then shows a bar that leads back here. An ended call says how it ended and closes.
Kirigami.Page {
    id: page

    readonly property var call: Sigmo.call
    readonly property bool ringing: call.state === "incoming"
    readonly property bool ended: call.state === "ended"
    readonly property bool showRemoteVideo: !call.group && call.video && call.remoteVideo && !ended
    // A group call with others in it: tiles instead of the big avatar.
    readonly property bool showTiles: call.group && !ringing && !ended && call.participants.count > 0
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
        value: page.call.group ? null : remoteVideo.videoSink
    }

    // ---- the devices of a group call
    GridView {
        id: tiles
        objectName: "callTiles"
        visible: page.showTiles
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: info.bottom
        anchors.bottom: callControls.top
        anchors.margins: Kirigami.Units.smallSpacing
        anchors.topMargin: Kirigami.Units.largeSpacing
        anchors.bottomMargin: Kirigami.Units.gridUnit
        model: page.showTiles ? page.call.participants : null
        clip: true
        interactive: contentHeight > height
        boundsBehavior: Flickable.StopAtBounds

        // Columns that give the largest tiles of a portrait shape on a phone and a landscape one on a wide
        // window; tiles fill the area, below a minimum height the grid scrolls.
        readonly property int columns: {
            const n = Math.max(1, page.call.participants.count);
            const aspect = width > height ? 4 / 3 : 3 / 4;
            let best = 1, bestSize = 0;
            for (let c = 1; c <= n; ++c) {
                const size = Math.min(width / c / aspect, height / Math.ceil(n / c));
                if (size > bestSize + 0.5) {
                    best = c;
                    bestSize = size;
                }
            }
            return best;
        }
        readonly property int rows: Math.ceil(Math.max(1, page.call.participants.count) / columns)
        cellWidth: Math.floor(width / columns)
        cellHeight: Math.floor(Math.max(height / rows, Kirigami.Units.gridUnit * 7))

        delegate: CallTile {
            width: tiles.cellWidth
            height: tiles.cellHeight
        }

        // The SFU sends each device's video in the size of its tile; tiles out of view get none, and none at all
        // while the tiles are hidden or the page is gone (back to the chats).
        function requestSizes() {
            const ratio = Screen.devicePixelRatio || 1;
            const requests = [];
            for (const item of contentItem.children) {
                if (item.demuxId === undefined || !item.visible)
                    continue;
                const shown = item.y + item.height > contentY && item.y < contentY + height;
                if (shown)
                    requests.push({ demux_id: item.demuxId, width: Math.round(item.width * ratio), height: Math.round(item.height * ratio) });
            }
            page.call.requestVideo(requests);
        }
        onCellWidthChanged: sizeTimer.restart()
        onCellHeightChanged: sizeTimer.restart()
        onCountChanged: sizeTimer.restart()
        onContentYChanged: sizeTimer.restart()
        onVisibleChanged: sizeTimer.restart()
        Component.onDestruction: page.call.requestVideo([])
        // A device that came while another left keeps the count.
        Connections {
            target: page.call.participants
            function onRowsInserted() { sizeTimer.restart() }
        }
        Timer {
            id: sizeTimer
            interval: 300
            onTriggered: tiles.visible ? tiles.requestSizes() : page.call.requestVideo([])
        }
    }

    // ---- who and how long
    ColumnLayout {
        id: info
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.top: parent.top
        anchors.topMargin: page.showRemoteVideo || page.showTiles ? Math.max(backButton.height, Kirigami.Units.gridUnit * 2) - Kirigami.Units.largeSpacing
                                                                  : Math.round(parent.height * 0.12)
        width: parent.width - Kirigami.Units.gridUnit * 2
        spacing: page.showTiles ? 0 : Kirigami.Units.largeSpacing

        ThreadAvatar {
            visible: !page.showRemoteVideo && !page.showTiles
            Layout.alignment: Qt.AlignHCenter
            Layout.preferredWidth: Math.round(Kirigami.Units.gridUnit * 7)
            Layout.preferredHeight: Layout.preferredWidth
            key: page.call.thread
            path: page.call.peer.avatar || ""
            name: page.call.peer.title || ""
        }
        Kirigami.Heading {
            Layout.fillWidth: true
            Layout.leftMargin: page.showTiles ? backButton.width : 0
            Layout.rightMargin: Layout.leftMargin
            horizontalAlignment: Text.AlignHCenter
            level: page.showTiles ? 3 : 1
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
                if (page.call.stateText.length > 0)
                    return page.call.stateText;
                if (page.call.group && page.call.participants.count === 0)
                    return i18nc("@info group call without others", "Waiting for others to join…");
                if (page.call.connectedAt <= 0)
                    return "";
                const parts = [Style.formatDuration(page.now - page.call.connectedAt)];
                if (page.call.group)
                    parts.push(i18ncp("people in a group call, this device included", "%1 person", "%1 people", Math.max(1, page.call.count)));
                else if (!page.call.remoteAudio)
                    parts.push(i18nc("the other side turned off their microphone", "muted"));
                return parts.join(" · ");
            }
        }
    }

    // ---- own camera, small: top right, in a group call with tiles above the controls
    Rectangle {
        objectName: "localPreview"
        anchors.right: parent.right
        anchors.margins: Kirigami.Units.largeSpacing
        y: page.showTiles ? callControls.y - height - Kirigami.Units.largeSpacing : backButton.height + Kirigami.Units.largeSpacing * 2
        width: Math.round(Math.min(parent.width, parent.height) * (page.showTiles ? 0.22 : 0.28))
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
        // Speaking in a group call: a frame as on the tiles.
        Rectangle {
            anchors.fill: parent
            radius: parent.radius
            color: "transparent"
            border.width: Math.max(2, Math.round(Kirigami.Units.smallSpacing * 0.75))
            border.color: "white"
            visible: page.call.group && page.call.speaking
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
            checked: !page.call.mic
            icon.name: page.call.mic ? "audio-input-microphone-symbolic" : "microphone-sensitivity-muted-symbolic"
            text: page.call.mic ? i18nc("@action:button turn the own microphone off", "Mute")
                                : i18nc("@action:button turn the own microphone on", "Unmute")
            onClicked: page.call.setMic(!page.call.mic)
        }
        CallButton {
            objectName: "cameraButton"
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

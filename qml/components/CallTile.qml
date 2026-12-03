// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import QtMultimedia
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// One device in a group call (a row of Sigmo.call.participants, as a delegate): its picture while its camera is on,
// else its avatar; the name with a crossed-out microphone when muted. A frame shows who is speaking.
Item {
    id: tile

    required property int demuxId
    required property string aci
    required property string name
    required property string avatar
    required property bool audio
    required property bool video
    required property bool speaking
    required property bool presenting

    objectName: "callTile"
    Accessible.role: Accessible.Graphic
    Accessible.name: audio ? name : i18nc("participant of a call, %1 is a name", "%1, muted", name)

    function attachSink() {
        Sigmo.call.setParticipantVideoSink(demuxId, output.videoSink);
    }
    onDemuxIdChanged: attachSink()
    Component.onCompleted: attachSink()

    Rectangle {
        id: face
        anchors.fill: parent
        anchors.margins: Kirigami.Units.smallSpacing / 2
        color: Qt.darker(Sigmo.avatarColor("c:" + tile.aci), 3)
        radius: Kirigami.Units.cornerRadius
        clip: true

        VideoOutput {
            id: output
            objectName: "participantVideo"
            anchors.fill: parent
            visible: tile.video
            // A shared screen is shown whole, a face fills the tile.
            fillMode: tile.presenting ? VideoOutput.PreserveAspectFit : VideoOutput.PreserveAspectCrop
        }

        ThreadAvatar {
            visible: !tile.video
            anchors.centerIn: parent
            width: Math.round(Math.min(face.width, face.height) * 0.42)
            height: width
            key: "c:" + tile.aci
            path: tile.avatar
            name: tile.name
        }

        // Name and muted microphone, bottom left.
        Rectangle {
            anchors.left: parent.left
            anchors.bottom: parent.bottom
            anchors.margins: Kirigami.Units.smallSpacing
            width: Math.min(nameRow.implicitWidth + Kirigami.Units.smallSpacing * 2, face.width - Kirigami.Units.smallSpacing * 2)
            height: nameRow.implicitHeight + Kirigami.Units.smallSpacing
            radius: height / 2
            color: Qt.rgba(0, 0, 0, 0.45)
            RowLayout {
                id: nameRow
                anchors.fill: parent
                anchors.leftMargin: Kirigami.Units.smallSpacing
                anchors.rightMargin: Kirigami.Units.smallSpacing
                spacing: Kirigami.Units.smallSpacing
                Kirigami.Icon {
                    objectName: "participantMuted"
                    visible: !tile.audio
                    source: "microphone-sensitivity-muted-symbolic"
                    color: "white"
                    implicitWidth: Kirigami.Units.iconSizes.small
                    implicitHeight: implicitWidth
                }
                QQC2.Label {
                    Layout.fillWidth: true
                    text: tile.name
                    color: "white"
                    elide: Text.ElideRight
                    font.pointSize: Style.smallPt
                }
            }
        }

        // Speaking: a frame around the tile.
        Rectangle {
            objectName: "speakingFrame"
            anchors.fill: parent
            radius: face.radius
            color: "transparent"
            border.width: Math.max(2, Math.round(Kirigami.Units.smallSpacing * 0.75))
            border.color: "white"
            visible: tile.speaking
        }
    }
}

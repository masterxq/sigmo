// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import QtMultimedia
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// Voice message or audio file in a bubble: play/pause, seekable progress, elapsed/total time, speed.
// The player is created on first use (play, seek, speed) of a file on the device: a media player per voice message
// would make opening a chat slow. Only one audio plays at a time (Style.playingAudio).
QQC2.Control {
    id: root

    // attachment object of the message {index, mime, file, state, size, name, ...}
    required property var attachment
    property bool outgoing: false

    readonly property bool ready: attachment.state === "ready" && (attachment.file || "").length > 0
    // Signal marks voice notes with a flag; without it (older cores) AAC or a missing file name is a good guess.
    readonly property bool voiceNote: attachment.voice_note !== undefined ? !!attachment.voice_note
                                      : attachment.mime === "audio/aac" || (attachment.name || "").length === 0
    readonly property var player: loader.item
    // Set on first use; the player stays while the delegate lives.
    property bool used: false
    readonly property bool playing: !!player && player.playbackState === MediaPlayer.PlayingState
    // The core reads the length from the file (duration_ms); the player knows it only after loading.
    readonly property real duration: player && player.duration > 0 ? player.duration : (attachment.duration_ms || 0)
    readonly property real position: player ? player.position : 0
    readonly property color fg: outgoing ? Style.outgoingText : Kirigami.Theme.textColor
    readonly property color subtle: outgoing ? Style.outgoingSubtle : Style.subtle(Kirigami.Theme)

    // Download request for an attachment that is not on the device yet.
    signal downloadRequested()

    function toggle() {
        if (!ready) {
            if (attachment.state !== "loading")
                downloadRequested();
            return;
        }
        if (!usePlayer())
            return;
        if (playing) {
            player.pause();
            return;
        }
        if (Style.playingAudio && Style.playingAudio !== root && Style.playingAudio.player)
            Style.playingAudio.player.pause();
        Style.playingAudio = root;
        player.play();
    }

    padding: 0
    implicitWidth: Kirigami.Units.gridUnit * 13
    Layout.fillWidth: true
    Accessible.role: Accessible.Button
    Accessible.name: voiceNote ? i18n("Voice message") : (attachment.name || i18n("Audio"))

    // The player, created if needed (null while the file is not on the device).
    function usePlayer() {
        if (ready)
            used = true;
        return loader.item;
    }

    Component.onDestruction: if (Style.playingAudio === root) Style.playingAudio = null

    Loader {
        id: loader
        active: root.ready && root.used
        sourceComponent: MediaPlayer {
            source: Sigmo.fileUrl(root.attachment.file)
            audioOutput: AudioOutput {}
            onPlaybackStateChanged: {
                // Back to the start when finished, like other messengers.
                if (playbackState === MediaPlayer.StoppedState && duration > 0 && position >= duration - 50)
                    position = 0;
            }
        }
    }

    contentItem: RowLayout {
        spacing: Kirigami.Units.smallSpacing

        QQC2.AbstractButton {
            id: playButton
            // at least 44 logical px for touch
            implicitWidth: Math.max(44, Math.round(Kirigami.Units.gridUnit * 2.4))
            implicitHeight: implicitWidth
            onClicked: root.toggle()
            Accessible.name: root.playing ? i18nc("@action:button", "Pause") : root.ready ? i18nc("@action:button", "Play")
                                                                                       : i18nc("@action:button", "Download")
            contentItem: Item {
                Rectangle {
                    anchors.centerIn: parent
                    width: Math.round(Kirigami.Units.gridUnit * 2.2)
                    height: width
                    radius: width / 2
                    color: root.outgoing ? Qt.rgba(1, 1, 1, playButton.pressed ? 0.35 : 0.22)
                                         : Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Style.accent, playButton.pressed ? 0.35 : 0.2)
                    Kirigami.Icon {
                        anchors.centerIn: parent
                        visible: root.attachment.state !== "loading"
                        implicitWidth: Kirigami.Units.iconSizes.smallMedium
                        implicitHeight: implicitWidth
                        source: root.playing ? "media-playback-pause" : root.ready ? "media-playback-start" : "download"
                        color: root.outgoing ? "white" : Style.accentText
                        isMask: true
                    }
                    QQC2.BusyIndicator {
                        anchors.fill: parent
                        running: root.attachment.state === "loading"
                        visible: running
                    }
                }
            }
        }

        ColumnLayout {
            Layout.fillWidth: true
            spacing: 0

            QQC2.Slider {
                id: slider
                Layout.fillWidth: true
                enabled: root.ready && root.duration > 0
                from: 0
                to: Math.max(1, root.duration)
                value: pressed ? value : root.position
                onMoved: if (root.usePlayer()) root.player.position = value
                Accessible.name: i18nc("@label:slider", "Playback position")
            }
            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing
                QQC2.Label {
                    Layout.fillWidth: true
                    font.pointSize: Style.smallPt
                    color: root.subtle
                    elide: Text.ElideRight
                    text: {
                        if (!root.ready)
                            return root.voiceNote ? i18n("Voice message, %1", Sigmo.formatSize(root.attachment.size || 0))
                                                  : (root.attachment.name || i18n("Audio")) + " · " + Sigmo.formatSize(root.attachment.size || 0);
                        const total = root.duration > 0 ? Style.formatDuration(root.duration) : "–:––";
                        const time = root.playing || root.position > 0 ? Style.formatDuration(root.position) + " / " + total : total;
                        return root.voiceNote ? time : (root.attachment.name || "") + " · " + time;
                    }
                }
            }
        }

        QQC2.AbstractButton {
            visible: root.ready
            implicitWidth: Math.max(44, speedLabel.implicitWidth + Kirigami.Units.smallSpacing * 2)
            implicitHeight: 44
            Accessible.name: i18nc("@action:button", "Playback speed")
            onClicked: {
                if (!root.usePlayer())
                    return;
                const rates = [1, 1.5, 2];
                root.player.playbackRate = rates[(rates.indexOf(root.player.playbackRate) + 1) % rates.length];
            }
            contentItem: QQC2.Label {
                id: speedLabel
                horizontalAlignment: Text.AlignHCenter
                verticalAlignment: Text.AlignVCenter
                text: (root.player ? root.player.playbackRate : 1).toLocaleString(Qt.locale(), "f", root.player && root.player.playbackRate % 1 ? 1 : 0) + "×"
                font.pointSize: Style.smallPt
                font.weight: Font.DemiBold
                color: root.fg
            }
            background: Item {
                Rectangle {
                    anchors.centerIn: parent
                    width: parent.width
                    height: Math.round(Kirigami.Units.gridUnit * 1.4)
                    radius: height / 2
                    color: root.outgoing ? Qt.rgba(1, 1, 1, 0.18) : Kirigami.ColorUtils.tintWithAlpha(Style.incomingBubble(Kirigami.Theme), Kirigami.Theme.textColor, 0.1)
                }
            }
        }
    }
}

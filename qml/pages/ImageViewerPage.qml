// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// Full-window image with pinch zoom: a local file or an image:// URL (phone book photos).
Kirigami.Page {
    id: page

    property string source
    // View-once media: no "Open with…"; the chat marks it as seen once the page closes.
    property bool viewOnce: false
    readonly property bool localFile: !source.startsWith("image:")

    signal closed()
    Component.onDestruction: closed()

    title: viewOnce ? i18nc("@title", "View-once photo") : i18nc("@title", "Image")
    padding: 0
    Kirigami.Theme.colorSet: Kirigami.Theme.Complementary
    Kirigami.Theme.inherit: false

    actions: [
        Kirigami.Action {
            visible: page.localFile && !page.viewOnce
            icon.name: "document-open"
            text: i18nc("@action:button", "Open with…")
            onTriggered: Qt.openUrlExternally(Sigmo.fileUrl(page.source))
        }
    ]

    Rectangle {
        anchors.fill: parent
        color: "black"
    }

    Flickable {
        id: flick
        anchors.fill: parent
        contentWidth: Math.max(width, image.width * image.scale)
        contentHeight: Math.max(height, image.height * image.scale)
        clip: true

        Image {
            id: image
            width: flick.width
            height: flick.height
            source: page.localFile ? Sigmo.fileUrl(page.source) : page.source
            fillMode: Image.PreserveAspectFit
            asynchronous: true
            // Photos of a phone camera are stored sideways with the turn in their EXIF data.
            autoTransform: true
            transformOrigin: Item.TopLeft
            PinchHandler {
                target: image
                minimumScale: 1
                maximumScale: 6
                rotationAxis.enabled: false
            }
            TapHandler {
                onDoubleTapped: image.scale = image.scale > 1 ? 1 : 2.5
            }
        }
    }
}

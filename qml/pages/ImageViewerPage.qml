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
    readonly property bool localFile: !source.startsWith("image:")

    title: i18nc("@title", "Image")
    padding: 0
    Kirigami.Theme.colorSet: Kirigami.Theme.Complementary
    Kirigami.Theme.inherit: false

    actions: [
        Kirigami.Action {
            visible: page.localFile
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

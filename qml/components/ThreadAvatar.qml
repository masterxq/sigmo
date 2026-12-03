// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami
import org.sigmo.models

// Round picture of a contact, group or "note to self", with initials (or a symbol) on a stable color as
// fallback. Self-made instead of Kirigami.Avatar to stay independent of its changing API.
Item {
    id: root

    // Thread id ("c:<aci>", "g:<hex>", "n:self") or "c:<aci>" for a person; selects the color.
    property string key
    // Local file path of the picture or an image:// URL (phone book photos), may be empty.
    property string path
    property string name
    property string kind: key.startsWith("g:") ? "group" : key.startsWith("n:") ? "self" : "contact"

    readonly property string initials: {
        // Words starting with a letter (letters have distinct upper and lower case, or are CJK etc. above U+3000).
        const isLetter = c => c.toUpperCase() !== c.toLowerCase() || c.charCodeAt(0) >= 0x3000;
        const words = name.trim().split(/\s+/).filter(w => w.length > 0 && isLetter(w[0]));
        if (words.length === 0)
            return "";
        const first = String.fromCodePoint(words[0].codePointAt(0));
        if (words.length === 1 || kind !== "contact")
            return first.toUpperCase();
        return (first + String.fromCodePoint(words[words.length - 1].codePointAt(0))).toUpperCase();
    }

    implicitWidth: Kirigami.Units.gridUnit * 2.5
    implicitHeight: implicitWidth
    Accessible.name: name
    Accessible.role: Accessible.Graphic

    Rectangle {
        anchors.fill: parent
        radius: width / 2
        visible: image.status !== Image.Ready
        gradient: Gradient {
            GradientStop { position: 0; color: Qt.lighter(Sigmo.avatarColor(root.key), 1.15) }
            GradientStop { position: 1; color: Sigmo.avatarColor(root.key) }
        }

        QQC2.Label {
            anchors.centerIn: parent
            visible: root.kind === "contact" && root.initials.length > 0
            text: root.initials
            color: "white"
            font.weight: Font.DemiBold
            font.pixelSize: Math.round(root.height * (root.initials.length > 1 ? 0.38 : 0.44))
        }
        Kirigami.Icon {
            anchors.centerIn: parent
            visible: root.kind !== "contact" || root.initials.length === 0
            width: Math.round(root.height * 0.5)
            height: width
            source: root.kind === "group" ? "group" : root.kind === "self" ? "document-edit" : "user"
            color: "white"
            isMask: true
        }
    }

    Image {
        id: image
        anchors.fill: parent
        visible: status === Image.Ready
        readonly property bool provided: root.path.startsWith("image:")
        // No pictures with SIGMO_PERF_OFF=avatars (diagnostics).
        source: !root.path || Sigmo.perfOff("avatars") ? "" : provided ? root.path : Sigmo.fileUrl(root.path)
        sourceSize.width: Math.round(root.width * 2)
        sourceSize.height: Math.round(root.height * 2)
        fillMode: Image.PreserveAspectCrop
        // Phone book photos come from the GUI thread.
        asynchronous: !provided
        cache: true
        // Round through a layer, as Kirigami.Avatar does: the layer holds the cropped picture, while a ShadowedTexture
        // fed with the Image would stretch its whole texture. The software renderer has no layers and shows it square.
        layer.enabled: GraphicsInfo.api !== GraphicsInfo.Software
        layer.effect: Kirigami.ShadowedTexture {
            radius: width / 2
            color: "transparent"
        }
    }
}

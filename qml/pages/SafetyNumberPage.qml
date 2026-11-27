// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.prison as Prison
import org.sigmo.models
import org.sigmo.ui

// Safety number of a contact, to compare in person or over another channel.
Kirigami.ScrollablePage {
    id: page

    property string aci
    property string name: Sigmo.displayName(aci)
    property var identity: Sigmo.identity(aci)

    PendingCommand {
        id: verifyCommand
        onSucceeded: page.identity = Sigmo.identity(page.aci)
    }

    title: i18nc("@title", "Safety number")

    ColumnLayout {
        spacing: Kirigami.Units.largeSpacing

        Rectangle {
            Layout.alignment: Qt.AlignHCenter
            implicitWidth: Math.min(page.width - Kirigami.Units.gridUnit * 4, Kirigami.Units.gridUnit * 11)
            implicitHeight: implicitWidth
            radius: Kirigami.Units.largeSpacing
            color: "white"
            Prison.Barcode {
                anchors.fill: parent
                anchors.margins: Kirigami.Units.largeSpacing
                barcodeType: Prison.Barcode.QRCode
                content: (page.identity.safety_number || "").replace(/\s/g, "")
                foregroundColor: "black"
                backgroundColor: "white"
            }
        }

        GridLayout {
            Layout.alignment: Qt.AlignHCenter
            columns: 4
            columnSpacing: Kirigami.Units.gridUnit
            rowSpacing: Kirigami.Units.smallSpacing
            Repeater {
                model: (page.identity.safety_number || "").split(/\s+/).filter(s => s.length > 0)
                QQC2.Label {
                    required property string modelData
                    text: modelData
                    font.family: "monospace"
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.25
                }
            }
        }

        QQC2.Label {
            Layout.fillWidth: true
            Layout.maximumWidth: Kirigami.Units.gridUnit * 24
            Layout.alignment: Qt.AlignHCenter
            wrapMode: Text.Wrap
            text: i18n("Compare these numbers with the ones on %1's device to make sure your conversation is end-to-end encrypted with the right person.", page.name)
        }

        QQC2.Button {
            Layout.alignment: Qt.AlignHCenter
            implicitHeight: Style.touchTarget
            icon.name: page.identity.verified ? "security-medium" : "security-high"
            text: page.identity.verified ? i18nc("@action:button", "Clear verification") : i18nc("@action:button", "Mark as verified")
            enabled: !verifyCommand.busy
            onClicked: verifyCommand.run(Sigmo.setVerified(page.aci, !page.identity.verified))
        }
        QQC2.Label {
            Layout.alignment: Qt.AlignHCenter
            visible: !!page.identity.verified
            text: i18n("Verified")
            color: Kirigami.Theme.positiveTextColor
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.prison as Prison
import org.sigmo.models
import org.sigmo.ui

// Link as secondary device: choose a name, then show the provisioning QR code for the phone to scan. Leaving the
// page cancels a linking that is still waiting.
Kirigami.ScrollablePage {
    id: page

    property bool started: false
    readonly property bool linking: Sigmo.accountState === "linking"
    readonly property bool codeShown: linking && Sigmo.provisioningUrl.length > 0

    title: i18nc("@title", "Link to your phone")

    function start() {
        started = true;
        linkCommand.run(Sigmo.linkSecondary(nameField.text.trim() || nameField.placeholderText));
    }

    // The outcome arrives as account state (linked) or Sigmo.linkError; nothing to show twice.
    PendingCommand {
        id: linkCommand
        handlesErrors: true
    }

    Component.onDestruction: if (Sigmo.accountState === "linking") Sigmo.cancelLinking()

    ColumnLayout {
        spacing: Kirigami.Units.largeSpacing

        ColumnLayout {
            visible: !page.started
            Layout.fillWidth: true
            Layout.maximumWidth: Kirigami.Units.gridUnit * 24
            Layout.alignment: Qt.AlignHCenter
            spacing: Kirigami.Units.largeSpacing

            QQC2.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: i18n("Give this device a name. It is shown in the list of linked devices on your phone.")
            }
            QQC2.TextField {
                id: nameField
                Layout.fillWidth: true
                placeholderText: i18nc("default device name", "Sigmo on Linux phone")
                onAccepted: page.start()
            }
            QQC2.Button {
                Layout.fillWidth: true
                implicitHeight: Style.touchTarget
                highlighted: true
                text: i18nc("@action:button", "Show QR code")
                icon.name: "view-barcode-qr"
                onClicked: page.start()
            }
        }

        ColumnLayout {
            visible: page.started
            Layout.fillWidth: true
            spacing: Kirigami.Units.largeSpacing

            Rectangle {
                Layout.alignment: Qt.AlignHCenter
                readonly property real side: Math.min(page.width - Kirigami.Units.gridUnit * 3, Kirigami.Units.gridUnit * 16,
                                                      Math.max(Kirigami.Units.gridUnit * 9, page.height - Kirigami.Units.gridUnit * 9))
                implicitWidth: side
                implicitHeight: side
                radius: Kirigami.Units.largeSpacing
                color: "white"
                Prison.Barcode {
                    anchors.fill: parent
                    anchors.margins: Kirigami.Units.largeSpacing
                    visible: page.codeShown
                    barcodeType: Prison.Barcode.QRCode
                    content: Sigmo.provisioningUrl
                    foregroundColor: "black"
                    backgroundColor: "white"
                }
                QQC2.BusyIndicator {
                    anchors.centerIn: parent
                    running: page.linking && !page.codeShown
                }
                Kirigami.Icon {
                    anchors.centerIn: parent
                    visible: !page.linking
                    source: "view-barcode-qr"
                    implicitWidth: Kirigami.Units.iconSizes.huge
                    implicitHeight: implicitWidth
                    color: "#bbbbbb"
                    isMask: true
                }
            }
            Kirigami.Heading {
                Layout.fillWidth: true
                horizontalAlignment: Text.AlignHCenter
                level: 3
                wrapMode: Text.Wrap
                text: i18n("Scan this code with Signal on your phone")
            }
            QQC2.Label {
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 24
                Layout.alignment: Qt.AlignHCenter
                wrapMode: Text.Wrap
                textFormat: Text.StyledText
                text: i18n("On your phone, open Signal, tap your profile picture, then <b>Linked devices</b> and <b>Link a new device</b>.")
            }
            Kirigami.InlineMessage {
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 24
                Layout.alignment: Qt.AlignHCenter
                visible: !page.linking && Sigmo.linkError.length > 0
                type: Kirigami.MessageType.Error
                text: Sigmo.linkError
            }
            RowLayout {
                Layout.alignment: Qt.AlignHCenter
                visible: page.linking
                QQC2.BusyIndicator {
                    running: page.linking
                    implicitWidth: Kirigami.Units.iconSizes.medium
                    implicitHeight: implicitWidth
                }
                QQC2.Label {
                    text: page.codeShown ? i18n("Waiting for your phone…") : i18n("Preparing…")
                    color: Kirigami.Theme.disabledTextColor
                }
            }
            QQC2.Label {
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 24
                Layout.alignment: Qt.AlignHCenter
                visible: page.codeShown
                wrapMode: Text.Wrap
                font.pointSize: Style.smallPt
                color: Kirigami.Theme.disabledTextColor
                text: i18n("After linking, Sigmo receives your contacts, groups and new messages. Messages from before linking stay on your phone.")
            }
            QQC2.Button {
                Layout.alignment: Qt.AlignHCenter
                text: i18nc("@action:button", "New code")
                icon.name: "view-refresh"
                onClicked: page.start()
            }
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.prison as Prison
import org.sigmo.models
import org.sigmo.ui

// Link as secondary device: choose a name, then show the provisioning QR code for the phone to scan.
Kirigami.ScrollablePage {
    id: page

    property bool started: false

    title: i18nc("@title", "Link to your phone")

    function start() {
        started = true;
        Sigmo.linkSecondary(nameField.text.trim() || nameField.placeholderText);
    }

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
                    visible: Sigmo.provisioningUrl.length > 0
                    barcodeType: Prison.Barcode.QRCode
                    content: Sigmo.provisioningUrl
                    foregroundColor: "black"
                    backgroundColor: "white"
                }
                QQC2.BusyIndicator {
                    anchors.centerIn: parent
                    running: Sigmo.provisioningUrl.length === 0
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
                text: i18n("On your phone, open Signal, tap your profile picture, then <b>Linked devices</b> and <b>Link a new device</b>. Your messages will appear here after linking.")
            }
            RowLayout {
                Layout.alignment: Qt.AlignHCenter
                QQC2.BusyIndicator {
                    running: Sigmo.provisioningUrl.length > 0
                    implicitWidth: Kirigami.Units.iconSizes.medium
                    implicitHeight: implicitWidth
                }
                QQC2.Label {
                    text: Sigmo.accountState === "linking" ? i18n("Waiting for your phone…") : i18n("Preparing…")
                    color: Kirigami.Theme.disabledTextColor
                }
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

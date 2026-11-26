// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.kirigamiaddons.formcard as FormCard
import org.sigmo.models
import org.sigmo.ui

// Devices linked to the account (from command "devices").
FormCard.FormCardPage {
    id: page

    property var devices: []
    property double request: -1

    title: i18nc("@title", "Linked devices")

    Component.onCompleted: request = Sigmo.requestDevices()

    Connections {
        target: Sigmo
        function onCommandFinished(id, ok, error, data) {
            if (id === page.request || (data && data.devices)) {
                page.request = -1;
                if (ok)
                    page.devices = data.devices || [];
            }
        }
    }

    FormCard.FormSectionText {
        Layout.topMargin: Kirigami.Units.gridUnit
        text: Sigmo.primaryDevice ? i18n("Devices that can read and send messages with your account.")
                                  : i18n("This device is linked to your phone. Manage devices on your phone.")
    }

    FormCard.FormCard {
        Repeater {
            model: page.devices
            delegate: FormCard.AbstractFormDelegate {
                id: deviceRow
                required property var modelData
                readonly property bool isThis: modelData.id === Sigmo.deviceId
                Layout.fillWidth: true
                contentItem: RowLayout {
                    spacing: Kirigami.Units.largeSpacing
                    Kirigami.Icon {
                        source: deviceRow.modelData.id === 1 ? "phone" : "computer-laptop"
                        implicitWidth: Kirigami.Units.iconSizes.medium
                        implicitHeight: implicitWidth
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 0
                        QQC2.Label {
                            Layout.fillWidth: true
                            text: (deviceRow.modelData.name || i18n("Device %1", deviceRow.modelData.id))
                                  + (deviceRow.isThis ? " " + i18nc("this device", "(this device)") : "")
                            font.weight: deviceRow.isThis ? Font.DemiBold : Font.Normal
                            elide: Text.ElideRight
                        }
                        QQC2.Label {
                            Layout.fillWidth: true
                            text: i18n("Linked %1 · last active %2", Sigmo.formatDay(deviceRow.modelData.created || 0),
                                       Sigmo.formatListTime(deviceRow.modelData.last_seen || 0))
                            font.pointSize: Style.smallPt
                            color: Kirigami.Theme.disabledTextColor
                            elide: Text.ElideRight
                        }
                    }
                    QQC2.ToolButton {
                        implicitWidth: Style.touchTarget
                        implicitHeight: Style.touchTarget
                        visible: Sigmo.primaryDevice && !deviceRow.isThis && deviceRow.modelData.id !== 1
                        icon.name: "edit-delete"
                        display: QQC2.AbstractButton.IconOnly
                        text: i18nc("@action:button", "Unlink")
                        onClicked: page.request = Sigmo.unlinkDevice(deviceRow.modelData.id)
                    }
                }
            }
        }
        FormCard.FormPlaceholderMessageDelegate {
            visible: page.devices.length === 0
            text: page.request >= 0 ? i18n("Loading…") : i18n("No devices")
        }
    }

    FormCard.FormCard {
        visible: Sigmo.primaryDevice
        Layout.topMargin: Kirigami.Units.largeSpacing
        FormCard.FormButtonDelegate {
            icon.name: "view-barcode-qr"
            text: i18nc("@action", "Link a new device")
            description: i18n("Scanning QR codes comes in a later version.")
            enabled: false
        }
    }
}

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
    property string loadError

    title: i18nc("@title", "Linked devices")

    function reload() {
        loadError = "";
        loadCommand.run(Sigmo.requestDevices());
    }
    Component.onCompleted: reload()

    PendingCommand {
        id: loadCommand
        handlesErrors: true
        onSucceeded: data => page.devices = data.devices || []
        onFailed: (error, text) => page.loadError = text
    }
    PendingCommand {
        id: unlinkCommand
        onSucceeded: page.reload()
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
                        enabled: !unlinkCommand.busy
                        onClicked: {
                            unlinkDialog.device = deviceRow.modelData;
                            unlinkDialog.open();
                        }
                    }
                }
            }
        }
        FormCard.FormPlaceholderMessageDelegate {
            visible: page.devices.length === 0
            text: loadCommand.busy ? i18n("Loading…") : page.loadError.length > 0 ? i18n("The list could not be loaded") : i18n("No devices")
            explanation: loadCommand.busy ? "" : page.loadError
        }
        FormCard.FormButtonDelegate {
            visible: !loadCommand.busy && page.loadError.length > 0
            icon.name: "view-refresh"
            text: i18nc("@action:button", "Try Again")
            onClicked: page.reload()
        }
    }

    Kirigami.PromptDialog {
        id: unlinkDialog
        property var device: ({})
        title: i18nc("@title:dialog", "Unlink %1?", unlinkDialog.device.name || i18n("Device %1", unlinkDialog.device.id || 0))
        subtitle: i18n("The device can no longer read or send messages with your account.")
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Unlink")
                icon.name: "edit-delete"
                onTriggered: {
                    unlinkDialog.close();
                    unlinkCommand.run(Sigmo.unlinkDevice(unlinkDialog.device.id));
                }
            }
        ]
    }
}

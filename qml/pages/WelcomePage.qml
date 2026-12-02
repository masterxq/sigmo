// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// First start: link to an existing phone (recommended) or register this number as the main device.
Kirigami.Page {
    id: page

    title: i18nc("@title", "Welcome")
    globalToolBarStyle: Kirigami.ApplicationHeaderStyle.None

    function previewStep(state, arg) {
        if (state === "welcome")
            return true;
        if (state === "link") {
            const p = applicationWindow().pushPage("pages/LinkDevicePage.qml");
            p.start();
            return true;
        }
        const p = applicationWindow().pushPage("pages/RegisterPage.qml");
        return p.previewStep(arg);
    }

    ColumnLayout {
        anchors.centerIn: parent
        width: Math.min(parent.width - Kirigami.Units.gridUnit * 2, Kirigami.Units.gridUnit * 22)
        spacing: Kirigami.Units.largeSpacing

        Image {
            Layout.alignment: Qt.AlignHCenter
            source: "qrc:/qt/qml/org/sigmo/ui/images/sigmo.svg"
            sourceSize.width: Kirigami.Units.gridUnit * 6
            sourceSize.height: Kirigami.Units.gridUnit * 6
        }
        Kirigami.Heading {
            Layout.fillWidth: true
            Layout.topMargin: Kirigami.Units.largeSpacing
            horizontalAlignment: Text.AlignHCenter
            text: i18nc("@title", "Sigmo")
            level: 1
        }
        QQC2.Label {
            Layout.fillWidth: true
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.Wrap
            text: i18n("Private messaging with Signal, made for Linux phones.")
        }

        Item { implicitHeight: Kirigami.Units.gridUnit }

        // The service stopped accepting this device: it was unlinked on the phone, or the number was registered
        // on another device. The chats stay here until the user sets up the same account again or removes them.
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: Sigmo.accountState === "unlinked"
            type: Kirigami.MessageType.Warning
            text: Sigmo.primaryDevice
                  ? i18n("Signal no longer accepts this device for %1, probably because the number was registered on another device. Register the number here again or link Sigmo to the other device. Your chats on this device are kept for that.", Sigmo.formatPhone(Sigmo.phoneNumber))
                  : i18n("This device was unlinked from your Signal account (%1). Link it to your phone again to go on. Your chats on this device are kept for that.", Sigmo.formatPhone(Sigmo.phoneNumber))
            actions: [
                Kirigami.Action {
                    text: i18nc("@action:button", "Remove chats")
                    icon.name: "edit-delete"
                    enabled: !removeCommand.busy
                    onTriggered: removeDialog.open()
                }
            ]
        }

        QQC2.Button {
            Layout.fillWidth: true
            implicitHeight: Style.touchTarget
            icon.name: "phone"
            text: i18nc("@action:button", "Link to my phone")
            highlighted: true
            onClicked: applicationWindow().pushPage("pages/LinkDevicePage.qml")
        }
        QQC2.Label {
            Layout.fillWidth: true
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.Wrap
            font.pointSize: Style.smallPt
            color: Kirigami.Theme.disabledTextColor
            text: i18n("Recommended if you already use Signal on another phone. Sigmo becomes a linked device.")
        }

        Item { implicitHeight: Kirigami.Units.smallSpacing }

        QQC2.Button {
            Layout.fillWidth: true
            implicitHeight: Style.touchTarget
            icon.name: "contact-new"
            text: i18nc("@action:button", "Register a phone number")
            onClicked: applicationWindow().pushPage("pages/RegisterPage.qml")
        }
        QQC2.Label {
            Layout.fillWidth: true
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.Wrap
            font.pointSize: Style.smallPt
            color: Kirigami.Theme.disabledTextColor
            text: i18n("Use Sigmo as your main Signal device. A Signal app registered with this number elsewhere will be signed out.")
        }

        Item { implicitHeight: Kirigami.Units.gridUnit }

        QQC2.Label {
            Layout.fillWidth: true
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.Wrap
            font.pointSize: Style.smallPt
            color: Kirigami.Theme.disabledTextColor
            text: i18n("Sigmo is an independent app and not affiliated with Signal Messenger LLC.")
        }
    }

    PendingCommand {
        id: removeCommand
    }

    Kirigami.PromptDialog {
        id: removeDialog
        title: i18nc("@title:dialog", "Remove chats?")
        subtitle: i18n("Messages, contacts and keys of the old account are removed from this device. Your chats stay on your other devices.")
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Remove")
                icon.name: "edit-delete"
                onTriggered: {
                    removeDialog.close();
                    removeCommand.run(Sigmo.logout());
                }
            }
        ]
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.kirigamiaddons.formcard as FormCard
import org.sigmo.models
import org.sigmo.ui

// Settings. Connection, notification and address book values live in the platform settings object
// (Sigmo.settings); the page shows defaults when it is missing.
FormCard.FormCardPage {
    id: page

    readonly property QtObject s: Sigmo.settings
    function value(name, fallback) {
        return s && s[name] !== undefined ? s[name] : fallback;
    }
    function set(name, v) {
        if (s)
            s[name] = v;
    }

    title: i18nc("@title", "Settings")

    // ---- profile
    FormCard.FormCard {
        Layout.topMargin: Kirigami.Units.gridUnit
        FormCard.AbstractFormDelegate {
            Layout.fillWidth: true
            onClicked: applicationWindow().openLayer("pages/ProfilePage.qml")
            contentItem: RowLayout {
                spacing: Kirigami.Units.largeSpacing
                ThreadAvatar {
                    Layout.preferredWidth: Kirigami.Units.gridUnit * 3
                    Layout.preferredHeight: Layout.preferredWidth
                    key: "c:" + Sigmo.aci
                    path: Sigmo.profile.avatar || ""
                    name: Sigmo.profile.name || ""
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0
                    Kirigami.Heading {
                        Layout.fillWidth: true
                        level: 3
                        text: Sigmo.profile.name || i18n("Set up your profile")
                        elide: Text.ElideRight
                    }
                    QQC2.Label {
                        Layout.fillWidth: true
                        text: Sigmo.formatPhone(Sigmo.phoneNumber)
                        color: Kirigami.Theme.disabledTextColor
                        elide: Text.ElideRight
                    }
                }
                FormCard.FormArrow {
                    direction: Qt.RightArrow
                }
            }
        }
    }

    // ---- connection
    FormCard.FormHeader {
        title: i18nc("@title:group", "Connection")
    }
    FormCard.FormCard {
        FormCard.FormRadioDelegate {
            text: i18nc("@option:radio", "Always connected")
            description: i18n("Messages arrive immediately while the phone is awake. Uses more battery.")
            checked: page.value("syncMode", "persistent") === "persistent"
            onToggled: if (checked) page.set("syncMode", "persistent")
        }
        FormCard.FormRadioDelegate {
            text: i18nc("@option:radio", "Save battery")
            description: i18n("Sigmo only checks for messages at intervals and when you open it.")
            checked: page.value("syncMode", "persistent") === "economical"
            onToggled: if (checked) page.set("syncMode", "economical")
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormComboBoxDelegate {
            id: wakeBox
            text: i18nc("@label:listbox", "Check while asleep")
            description: i18n("Wakes the phone briefly to fetch messages.")
            textRole: "text"
            valueRole: "value"
            model: [
                { text: i18nc("wakeup interval", "Never"), value: 0 },
                { text: i18np("Every minute", "Every %1 minutes", 5), value: 5 },
                { text: i18np("Every minute", "Every %1 minutes", 10), value: 10 },
                { text: i18np("Every minute", "Every %1 minutes", 15), value: 15 },
                { text: i18np("Every minute", "Every %1 minutes", 30), value: 30 },
                { text: i18n("Every hour"), value: 60 }
            ]
            Component.onCompleted: currentIndex = Math.max(0, indexOfValue(page.value("wakeupInterval", 15)))
            onActivated: page.set("wakeupInterval", currentValue)
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormSwitchDelegate {
            text: i18nc("@option:check", "Run in background")
            description: i18n("Start with the session and receive messages without the window open.")
            checked: page.value("runInBackground", true)
            onToggled: page.set("runInBackground", checked)
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormTextDelegate {
            text: i18nc("@label", "Status")
            description: {
                const state = { online: i18n("Connected"), connecting: i18n("Connecting…"), offline: i18n("Offline"),
                                draining: i18n("Fetching messages…") }[Sigmo.connectionState] || Sigmo.connectionState;
                const last = page.value("lastSync", 0);
                const next = page.value("nextSync", 0);
                let text = last > 0 ? i18n("%1, last fetched %2", state, Sigmo.formatDateTime(last)) : state;
                if (next > 0)
                    text += "\n" + i18n("Next check: %1", Sigmo.formatDateTime(next));
                return text;
            }
        }
    }

    // ---- notifications
    FormCard.FormHeader {
        title: i18nc("@title:group", "Notifications")
    }
    FormCard.FormCard {
        FormCard.FormSwitchDelegate {
            id: notifySwitch
            text: i18nc("@option:check", "Show notifications")
            checked: page.value("notificationsEnabled", true)
            onToggled: page.set("notificationsEnabled", checked)
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormComboBoxDelegate {
            enabled: notifySwitch.checked
            text: i18nc("@label:listbox", "Notification content")
            textRole: "text"
            valueRole: "value"
            model: [
                { text: i18n("Name and message"), value: "full" },
                { text: i18n("Name only"), value: "name" },
                { text: i18n("No name or message"), value: "hidden" }
            ]
            Component.onCompleted: currentIndex = Math.max(0, indexOfValue(page.value("notificationPreviewLevel", "name")))
            onActivated: page.set("notificationPreviewLevel", currentValue)
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormSwitchDelegate {
            enabled: notifySwitch.checked
            text: i18nc("@option:check", "Reply from notifications")
            description: i18n("Not yet supported by Plasma Mobile 6.7; works on the desktop.")
            checked: page.value("inlineReply", true)
            onToggled: page.set("inlineReply", checked)
        }
    }

    // ---- privacy (account options of the core; synced with the other devices)
    FormCard.FormHeader {
        title: i18nc("@title:group", "Privacy")
    }
    FormCard.FormCard {
        FormCard.FormSwitchDelegate {
            text: i18nc("@option:check", "Read receipts")
            description: i18n("If turned off, you will not see read receipts from others either.")
            checked: Sigmo.options.read_receipts !== undefined ? Sigmo.options.read_receipts : true
            onToggled: Sigmo.setOptions({ read_receipts: checked })
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormSwitchDelegate {
            text: i18nc("@option:check", "Typing indicators")
            description: i18n("If turned off, you will not see when others are typing either.")
            checked: Sigmo.options.typing_indicators !== undefined ? Sigmo.options.typing_indicators : true
            onToggled: Sigmo.setOptions({ typing_indicators: checked })
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormSwitchDelegate {
            text: i18nc("@option:check", "Generate link previews")
            description: i18n("Load previews for links you send.")
            checked: Sigmo.options.link_previews !== undefined ? Sigmo.options.link_previews : false
            onToggled: Sigmo.setOptions({ link_previews: checked })
        }
    }

    // ---- contacts
    FormCard.FormHeader {
        title: i18nc("@title:group", "Contacts")
    }
    FormCard.FormCard {
        FormCard.FormSwitchDelegate {
            enabled: page.value("addressBookAvailable", true)
            text: i18nc("@option:check", "Use phone book")
            description: page.value("addressBookAvailable", true)
                         ? i18n("Find which of your contacts use Signal. Phone numbers are checked through Signal's private contact discovery.")
                         : i18n("No address book is available on this system.")
            checked: page.value("addressBookEnabled", false)
            onToggled: page.set("addressBookEnabled", checked)
        }
    }

    // ---- layout
    FormCard.FormHeader {
        title: i18nc("@title:group", "Appearance")
    }
    FormCard.FormCard {
        FormCard.FormSwitchDelegate {
            text: i18nc("@option:check", "Collapse the chat list when a chat opens")
            description: i18n("On wide screens. Swipe in from the left edge to bring it back.")
            checked: page.value("autoCollapseWindow", true)
            onToggled: page.set("autoCollapseWindow", checked)
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormComboBoxDelegate {
            text: i18nc("@label:listbox", "Collapse to")
            textRole: "text"
            valueRole: "value"
            model: [
                { text: i18n("A column of pictures"), value: "rail" },
                { text: i18n("Nothing (hide the list)"), value: "hidden" }
            ]
            Component.onCompleted: currentIndex = Math.max(0, indexOfValue(applicationWindow().uiSettings.collapseTo))
            onActivated: applicationWindow().uiSettings.collapseTo = currentValue
        }
    }

    // ---- account
    FormCard.FormHeader {
        title: i18nc("@title:group", "Account")
    }
    FormCard.FormCard {
        FormCard.FormButtonDelegate {
            icon.name: "computer-laptop"
            text: i18nc("@action", "Linked devices")
            description: Sigmo.primaryDevice ? "" : i18n("This device is linked to your phone.")
            onClicked: applicationWindow().openLayer("pages/LinkedDevicesPage.qml")
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormButtonDelegate {
            visible: Sigmo.primaryDevice
            icon.name: "lock"
            text: i18nc("@action", "Change Signal PIN")
            onClicked: pinDialog.open()
        }
        FormCard.FormButtonDelegate {
            icon.name: "system-log-out"
            icon.color: Kirigami.Theme.negativeTextColor
            text: Sigmo.primaryDevice ? i18nc("@action", "Log out") : i18nc("@action", "Unlink this device")
            onClicked: logoutDialog.open()
        }
    }

    // ---- about
    FormCard.FormHeader {
        title: i18nc("@title:group", "About")
    }
    FormCard.FormCard {
        FormCard.FormTextDelegate {
            text: i18nc("@title", "Sigmo") + " " + Qt.application.version
            description: i18n("Messenger for Signal on Linux phones. Free software under the GNU AGPL 3.0 or later.")
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormTextDelegate {
            text: i18n("Not an official Signal app")
            description: i18n("Sigmo is not affiliated with Signal Messenger LLC. \"Signal\" is a trademark of Signal Messenger LLC.")
        }
    }
    Item { implicitHeight: Kirigami.Units.gridUnit }

    Kirigami.PromptDialog {
        id: logoutDialog
        title: Sigmo.primaryDevice ? i18nc("@title:dialog", "Log out?") : i18nc("@title:dialog", "Unlink this device?")
        subtitle: i18n("Messages and keys are removed from this device. Your chats stay on your other devices.")
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: Sigmo.primaryDevice ? i18nc("@action:button", "Log out") : i18nc("@action:button", "Unlink")
                icon.name: "system-log-out"
                onTriggered: {
                    logoutDialog.close();
                    Sigmo.logout();
                }
            }
        ]
    }

    Kirigami.Dialog {
        id: pinDialog
        title: i18nc("@title:dialog", "Change Signal PIN")
        standardButtons: Kirigami.Dialog.Save | Kirigami.Dialog.Cancel
        preferredWidth: Kirigami.Units.gridUnit * 20
        padding: Kirigami.Units.largeSpacing
        onAccepted: if (pinField.text.length >= 4) Sigmo.setPin(pinField.text)
        onOpened: pinField.text = ""
        ColumnLayout {
            QQC2.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: i18n("The PIN protects your account and restores your profile and contacts when you register again. At least 4 digits.")
            }
            Kirigami.PasswordField {
                id: pinField
                Layout.fillWidth: true
            }
        }
    }
}

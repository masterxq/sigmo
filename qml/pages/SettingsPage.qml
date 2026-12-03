// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.kirigamiaddons.formcard as FormCard
import org.sigmo.models
import org.sigmo.ui

// Settings, grouped: profile, sync, connection, notifications, privacy, contacts, media and storage, appearance,
// account, diagnostics, about. Values of the platform settings object (Sigmo.settings) that the platform does not
// offer are not shown.
FormCard.FormCardPage {
    id: page

    readonly property QtObject s: Sigmo.settings
    readonly property var storage: Sigmo.storageUsage()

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

    // ---- data from the phone (linked devices)
    FormCard.FormHeader {
        visible: !Sigmo.primaryDevice
        title: i18nc("@title:group", "Data from your phone")
    }
    FormCard.FormCard {
        visible: !Sigmo.primaryDevice
        Repeater {
            model: [
                { what: "contacts", text: i18nc("@label synced data", "Contacts") },
                { what: "groups", text: i18nc("@label synced data", "Groups") },
                { what: "blocked", text: i18nc("@label synced data", "Blocked people") },
                { what: "config", text: i18nc("@label synced data", "Settings") }
            ]
            delegate: FormCard.FormButtonDelegate {
                required property var modelData
                readonly property var entry: Sigmo.initialSync[modelData.what] || ({})
                readonly property bool running: entry.state === "requested" || entry.state === "running"
                icon.name: entry.state === "failed" ? "dialog-warning" : entry.state === "done" ? "checkmark" : "view-refresh"
                text: modelData.text
                description: SyncText.describe(entry)
                enabled: !running
                onClicked: Sigmo.requestSync(modelData.what)
            }
        }
        FormCard.FormTextDelegate {
            icon.name: "documentinfo"
            text: i18nc("@label", "Message history")
            description: i18n("Messages from before linking stay on your phone. Signal does not transfer them to linked devices.")
        }
    }

    // ---- connection
    FormCard.FormHeader {
        title: i18nc("@title:group", "Connection")
    }
    FormCard.FormCard {
        FormCard.FormRadioDelegate {
            visible: !!page.s && page.s.syncMode !== undefined
            text: i18nc("@option:radio", "Always connected")
            description: i18n("Messages arrive immediately while the phone is awake. Uses more battery.")
            checked: !!page.s && page.s.syncMode === "persistent"
            onToggled: if (checked) page.s.syncMode = "persistent"
        }
        FormCard.FormRadioDelegate {
            visible: !!page.s && page.s.syncMode !== undefined
            text: i18nc("@option:radio", "Save battery")
            description: i18n("Sigmo only checks for messages at intervals and when you open it.")
            checked: !!page.s && page.s.syncMode === "economical"
            onToggled: if (checked) page.s.syncMode = "economical"
        }
        FormCard.FormDelegateSeparator {}
        SettingComboBox {
            setting: "wakeupInterval"
            text: i18nc("@label:listbox", "Check while asleep")
            description: i18n("Wakes the phone briefly to fetch messages.")
            model: [
                { text: i18nc("wakeup interval", "Never"), value: 0 },
                { text: i18np("Every minute", "Every %1 minutes", 5), value: 5 },
                { text: i18np("Every minute", "Every %1 minutes", 10), value: 10 },
                { text: i18np("Every minute", "Every %1 minutes", 15), value: 15 },
                { text: i18np("Every minute", "Every %1 minutes", 30), value: 30 },
                { text: i18n("Every hour"), value: 60 }
            ]
        }
        FormCard.FormDelegateSeparator {}
        SettingSwitch {
            setting: "runInBackground"
            text: i18nc("@option:check", "Run in background")
            description: i18n("Start with the session and receive messages without the window open.")
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormButtonDelegate {
            icon.name: "view-refresh"
            text: i18nc("@label", "Status")
            description: SyncText.connection()
            enabled: !Sigmo.syncing
            onClicked: Sigmo.fetchNow()
        }
    }

    // ---- notifications
    FormCard.FormHeader {
        title: i18nc("@title:group", "Notifications")
    }
    FormCard.FormCard {
        SettingSwitch {
            id: notifySwitch
            setting: "notificationsEnabled"
            text: i18nc("@option:check", "Show notifications")
        }
        FormCard.FormDelegateSeparator {}
        SettingComboBox {
            setting: "notificationPreviewLevel"
            enabled: notifySwitch.checked
            text: i18nc("@label:listbox", "Notification content")
            model: [
                { text: i18n("Name and message"), value: "full" },
                { text: i18n("Name only"), value: "name" },
                { text: i18n("No name or message"), value: "hidden" }
            ]
        }
        FormCard.FormDelegateSeparator { visible: !Kirigami.Settings.isMobile }
        // Plasma Mobile does not offer replies in notifications yet.
        SettingSwitch {
            setting: "inlineReply"
            visible: available && !Kirigami.Settings.isMobile
            enabled: notifySwitch.checked
            text: i18nc("@option:check", "Reply from notifications")
        }
        FormCard.FormDelegateSeparator { visible: callsWhenMuted.visible }
        // The account's setting in the storage service, shared with the other devices.
        FormCard.FormSwitchDelegate {
            id: callsWhenMuted
            objectName: "callsWhenMutedSwitch"
            visible: Sigmo.call.available
            text: i18nc("@option:check", "Calls in muted chats")
            description: i18n("Calls ring even in chats you muted.")
            checked: !!Sigmo.options.calls_when_muted
            onToggled: Sigmo.setOptions({ calls_when_muted: checked })
        }
    }

    // ---- privacy (account options of the core; synced with the other devices, call relay excepted)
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
        FormCard.FormDelegateSeparator { visible: callsRelay.visible }
        // Only on this device, like in Signal.
        FormCard.FormSwitchDelegate {
            id: callsRelay
            objectName: "callsRelaySwitch"
            visible: Sigmo.call.available
            text: i18nc("@option:check", "Calls through Signal servers")
            description: i18n("A one-to-one call normally connects the two devices directly. The other side then sees your IP address, which tells roughly where you are and which provider you use. With this on, the call goes through a Signal server and the other side sees only the server. The call may then have a little more delay or lower quality. Group calls always go through Signal servers.")
            checked: !!Sigmo.options.calls_relay
            onToggled: Sigmo.setOptions({ calls_relay: checked })
        }
    }

    // ---- contacts
    FormCard.FormHeader {
        title: i18nc("@title:group", "Contacts")
    }
    FormCard.FormCard {
        SettingSwitch {
            setting: "addressBookEnabled"
            enabled: !!page.s && !!page.s.addressBookAvailable
            text: i18nc("@option:check", "Use phone book")
            description: enabled ? i18n("Find which of your contacts use Signal. Phone numbers are checked through Signal's private contact discovery.")
                                 : i18n("No address book is available on this system.")
        }
    }

    // ---- media and storage
    FormCard.FormHeader {
        visible: mediaCard.visible
        title: i18nc("@title:group", "Media and storage")
    }
    FormCard.FormCard {
        id: mediaCard
        visible: downloadBox.available || page.storage.db_bytes !== undefined
        SettingComboBox {
            id: downloadBox
            setting: "autoDownloadMaxBytes"
            text: i18nc("@label:listbox", "Download pictures and voice messages automatically")
            description: i18n("Larger files and other attachments download when you tap them.")
            model: [
                { text: i18nc("automatic download", "Never"), value: 0 },
                { text: i18nc("automatic download", "Up to %1", Sigmo.formatSize(1024 * 1024)), value: 1024 * 1024 },
                { text: i18nc("automatic download", "Up to %1", Sigmo.formatSize(2 * 1024 * 1024)), value: 2 * 1024 * 1024 },
                { text: i18nc("automatic download", "Up to %1", Sigmo.formatSize(5 * 1024 * 1024)), value: 5 * 1024 * 1024 },
                { text: i18nc("automatic download", "Up to %1", Sigmo.formatSize(10 * 1024 * 1024)), value: 10 * 1024 * 1024 },
                { text: i18nc("automatic download", "Up to %1", Sigmo.formatSize(25 * 1024 * 1024)), value: 25 * 1024 * 1024 }
            ]
        }
        FormCard.FormDelegateSeparator { visible: downloadBox.available }
        SettingSwitch {
            setting: "autoDownloadOnMetered"
            enabled: downloadBox.current !== 0
            text: i18nc("@option:check", "Also on mobile data")
        }
        FormCard.FormDelegateSeparator { visible: page.storage.db_bytes !== undefined }
        FormCard.FormTextDelegate {
            visible: page.storage.db_bytes !== undefined
            icon.name: "drive-harddisk"
            text: i18nc("@label", "Storage used")
            description: i18n("Messages %1 · attachments %2 · pictures of people %3",
                              Sigmo.formatSize(page.storage.db_bytes || 0), Sigmo.formatSize(page.storage.attachments_bytes || 0),
                              Sigmo.formatSize(page.storage.avatars_bytes || 0))
        }
    }

    // ---- layout
    FormCard.FormHeader {
        title: i18nc("@title:group", "Appearance")
    }
    FormCard.FormCard {
        SettingSwitch {
            id: collapseSwitch
            setting: "autoCollapseWindow"
            text: i18nc("@option:check", "Collapse the chat list when a chat opens")
            description: i18n("On wide screens. Swipe in from the left edge to bring it back.")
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
        // Only a note: the PIN belongs to the primary device, and Sigmo as primary device cannot set one yet.
        FormCard.FormTextDelegate {
            icon.name: "lock"
            text: i18nc("@label", "Signal PIN and registration lock")
            description: Sigmo.primaryDevice
                         ? i18n("Sigmo cannot set a Signal PIN yet, so registration lock is off for this account.")
                         : i18n("Managed by Signal on your phone (Settings, Account).")
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormButtonDelegate {
            icon.name: "system-log-out"
            icon.color: Kirigami.Theme.negativeTextColor
            text: Sigmo.primaryDevice ? i18nc("@action", "Log out") : i18nc("@action", "Unlink this device")
            enabled: !logoutCommand.busy
            onClicked: logoutDialog.open()
        }
    }

    // ---- diagnostics
    FormCard.FormHeader {
        visible: !!page.s && page.s.logLevel !== undefined
        title: i18nc("@title:group", "Diagnostics")
    }
    FormCard.FormCard {
        visible: !!page.s && page.s.logLevel !== undefined
        SettingComboBox {
            setting: "logLevel"
            text: i18nc("@label:listbox", "Log detail")
            description: i18n("More detail helps to find errors, but makes the log larger.")
            model: [
                { text: i18nc("log level", "Errors only"), value: "quiet" },
                { text: i18nc("log level", "Normal"), value: "normal" },
                { text: i18nc("log level", "Detailed"), value: "debug" },
                { text: i18nc("log level", "Everything"), value: "trace" }
            ]
        }
        FormCard.FormDelegateSeparator {}
        SettingSwitch {
            setting: "logToFile"
            text: i18nc("@option:check", "Write log to a file")
            description: page.s && page.s.logFile ? page.s.logFile : ""
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormButtonDelegate {
            visible: !!page.s && typeof page.s.exportLog === "function"
            enabled: !!page.s && !!page.s.logToFile
            icon.name: "document-save-as"
            text: i18nc("@action", "Save log…")
            description: i18n("The log can contain names and phone numbers. Share it only with people you trust and delete the copy when it is no longer needed.")
            onClicked: logDialog.open()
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

    PendingCommand {
        id: logoutCommand
    }

    FileDialog {
        id: logDialog
        title: i18nc("@title:window", "Save log")
        fileMode: FileDialog.SaveFile
        onAccepted: applicationWindow().showPassiveNotification(page.s.exportLog(selectedFile) ? i18n("Log saved") : i18n("The log could not be saved."))
    }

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
                    logoutCommand.run(Sigmo.logout());
                }
            }
        ]
    }
}

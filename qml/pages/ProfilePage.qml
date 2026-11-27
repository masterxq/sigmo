// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.kirigamiaddons.formcard as FormCard
import org.sigmo.models
import org.sigmo.ui

// Own profile: picture, name, about. Visible to people you chat with.
FormCard.FormCardPage {
    id: page

    readonly property var profile: Sigmo.profile
    readonly property bool dirty: givenField.text !== (profile.given_name || "") || familyField.text !== (profile.family_name || "")
                                  || aboutField.text !== (profile.about || "")

    title: i18nc("@title", "Profile")

    function save() {
        saveCommand.run(Sigmo.setProfile({ given_name: givenField.text.trim(), family_name: familyField.text.trim(), about: aboutField.text.trim() }));
    }

    PendingCommand {
        id: saveCommand
        onSucceeded: applicationWindow().showPassiveNotification(i18n("Profile saved"))
    }
    PendingCommand {
        id: pictureCommand
    }

    actions: [
        Kirigami.Action {
            icon.name: "document-save"
            text: i18nc("@action:button", "Save")
            enabled: page.dirty && givenField.text.trim().length > 0 && !saveCommand.busy
            onTriggered: page.save()
        }
    ]

    AvatarPicker {
        Layout.alignment: Qt.AlignHCenter
        Layout.topMargin: Kirigami.Units.gridUnit
        implicitWidth: Kirigami.Units.gridUnit * 7
        key: "c:" + Sigmo.aci
        path: page.profile.avatar || ""
        name: page.profile.name || ""
        enabled: !pictureCommand.busy
        dialogTitle: i18nc("@title:window", "Choose profile picture")
        onChosen: localPath => pictureCommand.run(Sigmo.setProfile({ avatar: localPath }))
        onRemoved: pictureCommand.run(Sigmo.setProfile({ avatar: "" }))
        QQC2.BusyIndicator {
            anchors.centerIn: parent
            running: pictureCommand.busy
            visible: running
        }
    }

    FormCard.FormHeader {
        title: i18nc("@title:group", "Name")
    }
    FormCard.FormCard {
        FormCard.FormTextFieldDelegate {
            id: givenField
            label: i18nc("@label:textbox", "First name (required)")
            text: page.profile.given_name || ""
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormTextFieldDelegate {
            id: familyField
            label: i18nc("@label:textbox", "Last name (optional)")
            text: page.profile.family_name || ""
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormTextFieldDelegate {
            id: aboutField
            label: i18nc("@label:textbox", "About")
            placeholderText: i18nc("@info:placeholder", "A few words about you")
            text: page.profile.about || ""
        }
    }

    FormCard.FormCard {
        Layout.topMargin: Kirigami.Units.largeSpacing
        FormCard.FormButtonDelegate {
            icon.name: "document-save"
            text: i18nc("@action:button", "Save")
            enabled: page.dirty && givenField.text.trim().length > 0 && !saveCommand.busy
            onClicked: page.save()
        }
    }

    FormCard.FormHeader {
        title: i18nc("@title:group", "Account")
    }
    FormCard.FormCard {
        FormCard.FormTextDelegate {
            icon.name: "phone"
            text: i18nc("@label", "Phone number")
            description: Sigmo.formatPhone(page.profile.number || Sigmo.phoneNumber)
        }
        FormCard.FormDelegateSeparator {}
        FormCard.FormTextDelegate {
            icon.name: "user"
            text: i18nc("@label", "Username")
            description: page.profile.username ? "@" + page.profile.username : i18n("Not set")
        }
    }
    FormCard.FormSectionText {
        text: i18n("Your profile is end-to-end encrypted and visible to your contacts and to people you message.")
    }
}

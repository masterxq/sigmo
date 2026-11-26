// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import QtQuick.Dialogs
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
        Sigmo.setProfile({ given_name: givenField.text.trim(), family_name: familyField.text.trim(), about: aboutField.text.trim() });
        applicationWindow().showPassiveNotification(i18n("Profile saved"));
    }

    actions: [
        Kirigami.Action {
            icon.name: "document-save"
            text: i18nc("@action:button", "Save")
            enabled: page.dirty && givenField.text.trim().length > 0
            onTriggered: page.save()
        }
    ]

    FileDialog {
        id: pictureDialog
        title: i18nc("@title:window", "Choose profile picture")
        nameFilters: [i18n("Images (*.png *.jpg *.jpeg *.webp)")]
        onAccepted: Sigmo.setProfile({ avatar: Sigmo.localPath(selectedFile) })
    }

    Item {
        Layout.fillWidth: true
        Layout.topMargin: Kirigami.Units.gridUnit
        implicitHeight: Kirigami.Units.gridUnit * 7
        QQC2.AbstractButton {
            anchors.centerIn: parent
            width: Kirigami.Units.gridUnit * 7
            height: width
            onClicked: pictureMenu.open()
            Accessible.name: i18nc("@action:button", "Change profile picture")
            contentItem: ThreadAvatar {
                key: "c:" + Sigmo.aci
                path: page.profile.avatar || ""
                name: page.profile.name || ""
            }
            Rectangle {
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                width: Kirigami.Units.gridUnit * 2.2
                height: width
                radius: width / 2
                color: Style.accent
                border.width: 3
                border.color: Kirigami.Theme.backgroundColor
                Kirigami.Icon {
                    anchors.centerIn: parent
                    width: Kirigami.Units.iconSizes.small
                    height: width
                    source: "camera-photo"
                    color: "white"
                    isMask: true
                }
            }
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
            enabled: page.dirty && givenField.text.trim().length > 0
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

    ActionSheet {
        id: pictureMenu
        actions: [
            Kirigami.Action {
                icon.name: "document-open"
                text: (page.profile.avatar || "").length > 0 ? i18nc("@action", "Change picture…") : i18nc("@action", "Choose picture…")
                onTriggered: pictureDialog.open()
            },
            Kirigami.Action {
                icon.name: "edit-delete"
                text: i18nc("@action", "Remove picture")
                visible: (page.profile.avatar || "").length > 0
                onTriggered: Sigmo.setProfile({ avatar: "" })
            }
        ]
    }
}

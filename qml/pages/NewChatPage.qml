// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// Start a conversation: pick a contact, or find someone by phone number or username.
Kirigami.ScrollablePage {
    id: page

    readonly property string query: searchField.text.trim()
    readonly property bool looksLikePhone: /^[+0-9][0-9 ()\/-]{3,}$/.test(query)
    readonly property bool looksLikeUsername: !looksLikePhone && /^@?[A-Za-z][A-Za-z0-9_]{1,31}\.[0-9]{2,9}$/.test(query)
    property double pendingLookup: -1

    title: i18nc("@title", "New chat")

    function lookup() {
        const value = looksLikePhone ? Sigmo.toE164(Sigmo.defaultCountryCode(), query) : query;
        pendingLookup = Sigmo.lookupContact(value);
    }

    Connections {
        target: Sigmo
        function onCommandFinished(id, ok, error, data) {
            if (id !== page.pendingLookup)
                return;
            page.pendingLookup = -1;
            if (ok && data.aci)
                applicationWindow().openThread(Sigmo.threadForContact(data.aci));
            else
                notFound.visible = true;
        }
    }

    header: QQC2.Control {
        padding: Kirigami.Units.largeSpacing
        contentItem: Kirigami.SearchField {
            id: searchField
            placeholderText: i18nc("@info:placeholder", "Name, phone number or username")
            inputMethodHints: Qt.ImhNoPredictiveText
            onTextChanged: notFound.visible = false
            onAccepted: if (page.looksLikePhone || page.looksLikeUsername) page.lookup()
            Component.onCompleted: forceActiveFocus()
        }
    }

    ListView {
        id: list
        model: ContactModel {
            id: contacts
            filterText: page.looksLikePhone ? "" : page.query
        }
        section.property: "section"
        section.delegate: Kirigami.ListSectionHeader {
            required property string section
            width: ListView.view.width
            text: section
        }

        header: ColumnLayout {
            width: ListView.view.width
            spacing: 0

            Kirigami.InlineMessage {
                id: notFound
                Layout.fillWidth: true
                Layout.margins: Kirigami.Units.largeSpacing
                type: Kirigami.MessageType.Warning
                visible: false
                text: page.looksLikePhone ? i18n("%1 is not on Signal.", page.query) : i18n("No user named %1 found.", page.query)
            }

            QQC2.ItemDelegate {
                Layout.fillWidth: true
                visible: page.query.length === 0
                implicitHeight: Style.touchTarget * 1.2
                icon.name: "group"
                text: i18nc("@action", "New group")
                onClicked: applicationWindow().openLayer("pages/NewGroupPage.qml")
            }
            QQC2.ItemDelegate {
                Layout.fillWidth: true
                visible: page.looksLikePhone || page.looksLikeUsername
                implicitHeight: Style.touchTarget * 1.2
                enabled: page.pendingLookup < 0
                icon.name: page.looksLikePhone ? "phone" : "user"
                text: page.looksLikePhone ? i18nc("@action", "Message %1", Sigmo.formatPhone(Sigmo.toE164(Sigmo.defaultCountryCode(), page.query)))
                                          : i18nc("@action", "Message @%1", page.query.replace(/^@/, ""))
                onClicked: page.lookup()
                QQC2.BusyIndicator {
                    anchors.right: parent.right
                    anchors.verticalCenter: parent.verticalCenter
                    running: page.pendingLookup >= 0
                    visible: running
                }
            }
            QQC2.Label {
                Layout.fillWidth: true
                Layout.margins: Kirigami.Units.largeSpacing
                visible: page.query.length > 0 && !page.looksLikePhone && !page.looksLikeUsername && contacts.count === 0
                wrapMode: Text.Wrap
                color: Kirigami.Theme.disabledTextColor
                text: i18n("Enter a phone number with country code or a username like name.42.")
            }
            QQC2.Label {
                Layout.fillWidth: true
                Layout.margins: Kirigami.Units.largeSpacing
                visible: page.query.length === 0 && Sigmo.settings && Sigmo.settings.addressBookAvailable && !Sigmo.settings.addressBookEnabled
                wrapMode: Text.Wrap
                font.pointSize: Style.smallPt
                color: Kirigami.Theme.disabledTextColor
                text: i18n("Tip: turn on \"Use phone book\" in the settings to see which of your contacts use Signal.")
            }
        }

        delegate: QQC2.ItemDelegate {
            id: contactRow
            required property string aci
            required property string name
            required property string avatar
            required property string subtitle
            width: ListView.view.width
            implicitHeight: Kirigami.Units.gridUnit * 3.4
            onClicked: applicationWindow().openThread(Sigmo.threadForContact(aci))
            contentItem: RowLayout {
                spacing: Kirigami.Units.largeSpacing
                ThreadAvatar {
                    Layout.preferredWidth: Kirigami.Units.gridUnit * 2.4
                    Layout.preferredHeight: Layout.preferredWidth
                    key: "c:" + contactRow.aci
                    path: contactRow.avatar
                    name: contactRow.name
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0
                    QQC2.Label {
                        Layout.fillWidth: true
                        text: contactRow.name || contactRow.subtitle
                        elide: Text.ElideRight
                    }
                    QQC2.Label {
                        Layout.fillWidth: true
                        visible: contactRow.name.length > 0 && text.length > 0
                        text: contactRow.subtitle
                        font.pointSize: Style.smallPt
                        color: Kirigami.Theme.disabledTextColor
                        elide: Text.ElideRight
                    }
                }
            }
        }
    }
}

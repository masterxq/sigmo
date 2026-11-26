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
            const p = applicationWindow().pageStack.push(Qt.resolvedUrl("LinkDevicePage.qml"));
            p.start();
            return true;
        }
        const p = applicationWindow().pageStack.push(Qt.resolvedUrl("RegisterPage.qml"));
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

        QQC2.Button {
            Layout.fillWidth: true
            implicitHeight: Style.touchTarget
            icon.name: "phone"
            text: i18nc("@action:button", "Link to my phone")
            highlighted: true
            onClicked: applicationWindow().pageStack.push(Qt.resolvedUrl("LinkDevicePage.qml"))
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
            onClicked: applicationWindow().pageStack.push(Qt.resolvedUrl("RegisterPage.qml"))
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
}

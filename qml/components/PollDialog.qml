// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.ui

// A new poll: question, two to ten options, single or multiple choice.
Kirigami.Dialog {
    id: root

    property var options: ["", ""]
    readonly property var filled: options.map(o => o.trim()).filter(o => o.length > 0)
    readonly property bool valid: question.text.trim().length > 0 && filled.length >= 2

    signal create(string question, var options, bool multiple)

    title: i18nc("@title:dialog", "New poll")
    preferredWidth: Kirigami.Units.gridUnit * 22
    padding: Kirigami.Units.largeSpacing
    standardButtons: Kirigami.Dialog.Cancel

    onOpened: {
        question.text = "";
        options = ["", ""];
        multiple.checked = false;
        question.forceActiveFocus();
    }

    customFooterActions: [
        Kirigami.Action {
            text: i18nc("@action:button", "Send poll")
            icon.name: "document-send"
            enabled: root.valid
            onTriggered: {
                root.create(question.text.trim(), root.filled, multiple.checked);
                root.close();
            }
        }
    ]

    ColumnLayout {
        spacing: Kirigami.Units.smallSpacing

        QQC2.TextField {
            id: question
            Layout.fillWidth: true
            placeholderText: i18nc("@info:placeholder", "Question")
        }
        Repeater {
            model: root.options.length
            delegate: QQC2.TextField {
                required property int index
                Layout.fillWidth: true
                placeholderText: i18nc("@info:placeholder", "Option %1", index + 1)
                text: root.options[index]
                onTextEdited: {
                    const list = root.options.slice();
                    list[index] = text;
                    root.options = list;
                }
            }
        }
        QQC2.Button {
            visible: root.options.length < 10
            icon.name: "list-add"
            text: i18nc("@action:button", "Add option")
            onClicked: root.options = root.options.concat([""])
        }
        QQC2.Switch {
            id: multiple
            text: i18nc("@option:check", "Allow several answers")
        }
    }
}

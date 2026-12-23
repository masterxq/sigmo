// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// Above the input field of a chat: how many messages are scheduled here. Tapping it lists them, to send one now,
// change its time or text, or delete it. Scheduled messages stay on this device.
QQC2.ItemDelegate {
    id: root

    property string threadId
    // [{id, at, body, mentions, attachments: [{name, mime}]}] from the core, earliest first.
    property var items: []
    readonly property int count: items.length

    function reload() {
        items = threadId ? Sigmo.scheduledMessages(threadId) : [];
        if (count === 0)
            listDialog.close();
    }
    // The mentions of `old` ([{start, length, aci}] in `oldBody`) where their "@Name" still stands in `body`.
    function keepMentions(oldBody, old, body) {
        const ranges = [];
        for (const m of old || []) {
            const needle = oldBody.substr(m.start, m.length);
            for (let i = body.indexOf(needle); i >= 0; i = body.indexOf(needle, i + needle.length)) {
                if (!ranges.some(r => i < r.start + r.length && r.start < i + needle.length))
                    ranges.push({ start: i, length: needle.length, aci: m.aci });
            }
        }
        return ranges.sort((a, b) => a.start - b.start);
    }

    onThreadIdChanged: reload()
    Component.onCompleted: reload()

    Connections {
        target: Sigmo
        function onScheduledChanged(thread) {
            if (thread === root.threadId || thread === "")
                root.reload();
        }
    }

    visible: count > 0
    focusPolicy: Qt.TabFocus
    text: i18np("%1 scheduled message", "%1 scheduled messages", count)
    icon.name: "chronometer"
    onClicked: listDialog.open()
    contentItem: RowLayout {
        spacing: Kirigami.Units.largeSpacing
        Kirigami.Icon {
            implicitWidth: Kirigami.Units.iconSizes.small
            implicitHeight: implicitWidth
            source: "chronometer"
            color: Style.accentText
        }
        QQC2.Label {
            Layout.fillWidth: true
            text: root.count > 0 ? i18nc("scheduled messages: count, next time", "%1 · next: %2", root.text, Style.formatDayTime(root.items[0].at)) : ""
            elide: Text.ElideRight
            font.pointSize: Style.smallPt
        }
        Kirigami.Icon {
            implicitWidth: Kirigami.Units.iconSizes.small
            implicitHeight: implicitWidth
            source: "go-up"
        }
    }

    // The scheduled messages of the chat.
    Kirigami.Dialog {
        id: listDialog
        property var current: null
        title: i18nc("@title:dialog", "Scheduled messages")
        preferredWidth: Kirigami.Units.gridUnit * 24
        standardButtons: Kirigami.Dialog.Close

        ColumnLayout {
            spacing: 0
            Repeater {
                model: root.items
                delegate: QQC2.ItemDelegate {
                    id: entry
                    required property var modelData
                    required property int index
                    Layout.fillWidth: true
                    onClicked: {
                        listDialog.current = modelData;
                        entryMenu.popup(entry);
                    }
                    contentItem: ColumnLayout {
                        spacing: Kirigami.Units.smallSpacing
                        QQC2.Label {
                            Layout.fillWidth: true
                            text: Style.formatDayTime(entry.modelData.at)
                            font.weight: Font.DemiBold
                            font.pointSize: Style.smallPt
                            color: Style.accentText
                        }
                        QQC2.Label {
                            Layout.fillWidth: true
                            visible: text.length > 0
                            text: entry.modelData.body
                            wrapMode: Text.Wrap
                            maximumLineCount: 3
                            elide: Text.ElideRight
                        }
                        QQC2.Label {
                            Layout.fillWidth: true
                            visible: (entry.modelData.attachments || []).length > 0
                            text: "📎 " + (entry.modelData.attachments || []).map(a => a.name).join(", ")
                            elide: Text.ElideMiddle
                            font.pointSize: Style.smallPt
                            color: Kirigami.Theme.disabledTextColor
                        }
                    }
                }
            }
        }
    }

    QQC2.Menu {
        id: entryMenu
        QQC2.MenuItem {
            text: i18nc("@action:inmenu", "Send now")
            icon.name: "document-send"
            onTriggered: Sigmo.sendScheduledNow(listDialog.current.id)
        }
        QQC2.MenuItem {
            text: i18nc("@action:inmenu", "Change time")
            icon.name: "chronometer"
            onTriggered: {
                timeDialog.at = listDialog.current.at;
                timeDialog.open();
            }
        }
        QQC2.MenuItem {
            text: i18nc("@action:inmenu", "Edit text")
            icon.name: "document-edit"
            onTriggered: textDialog.open()
        }
        QQC2.MenuItem {
            text: i18nc("@action:inmenu", "Delete")
            icon.name: "edit-delete"
            onTriggered: Sigmo.deleteScheduled(listDialog.current.id)
        }
    }

    ScheduleDialog {
        id: timeDialog
        title: i18nc("@title:dialog", "Change time")
        onChosen: at => Sigmo.updateScheduled(listDialog.current.id, at, listDialog.current.body, listDialog.current.mentions)
    }

    Kirigami.Dialog {
        id: textDialog
        title: i18nc("@title:dialog", "Edit scheduled message")
        preferredWidth: Kirigami.Units.gridUnit * 22
        padding: Kirigami.Units.largeSpacing
        standardButtons: Kirigami.Dialog.Cancel
        onOpened: {
            textArea.text = listDialog.current.body;
            textArea.forceActiveFocus();
        }
        customFooterActions: [
            Kirigami.Action {
                text: i18nc("@action:button", "Save")
                icon.name: "dialog-ok-apply"
                enabled: textArea.text.trim().length > 0 || (listDialog.current && listDialog.current.attachments.length > 0)
                onTriggered: {
                    const c = listDialog.current;
                    const body = textArea.text.trim();
                    Sigmo.updateScheduled(c.id, 0, body, root.keepMentions(c.body, c.mentions, body));
                    textDialog.close();
                }
            }
        ]
        QQC2.TextArea {
            id: textArea
            wrapMode: TextEdit.Wrap
        }
    }
}

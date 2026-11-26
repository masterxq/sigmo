// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import QtQuick.Dialogs
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// Message input: reply/edit banner, attachment previews, growing text field, send button.
QQC2.Control {
    id: root

    property string threadId
    // {author, author_name, ts, body} of the message being answered, or null
    property var replyTo: null
    // {ts, body} of the own message being edited, or null
    property var editing: null
    property var attachments: []

    readonly property bool canSend: (text.trim().length > 0 || attachments.length > 0)
    property alias text: field.text

    signal sent()

    function focusInput() {
        field.forceActiveFocus();
    }
    function startReply(msg) {
        editing = null;
        replyTo = msg;
        focusInput();
    }
    function startEdit(msg) {
        replyTo = null;
        attachments = [];
        editing = msg;
        field.text = msg.body;
        field.cursorPosition = field.length;
        focusInput();
    }
    function cancel() {
        if (editing)
            field.text = "";
        editing = null;
        replyTo = null;
    }
    function send() {
        if (!canSend)
            return;
        const body = field.text.trim();
        if (editing) {
            if (body !== editing.body && body.length > 0)
                Sigmo.editMessage(threadId, editing.ts, body);
        } else {
            const quote = replyTo ? { author: replyTo.author, ts: replyTo.ts } : {};
            Sigmo.sendMessage(threadId, body, quote, attachments);
        }
        typingTimer.stop();
        if (typingTimer.announced)
            Sigmo.sendTyping(threadId, false);
        typingTimer.announced = false;
        field.text = "";
        attachments = [];
        editing = null;
        replyTo = null;
        sent();
    }

    // Typing notifications: start on input, stop after a pause.
    Timer {
        id: typingTimer
        property bool announced: false
        interval: 5000
        onTriggered: {
            if (announced)
                Sigmo.sendTyping(root.threadId, false);
            announced = false;
        }
    }

    FileDialog {
        id: fileDialog
        title: i18nc("@title:window", "Attach files")
        fileMode: FileDialog.OpenFiles
        onAccepted: {
            let list = root.attachments.slice();
            for (const u of selectedFiles)
                list.push(Sigmo.localPath(u));
            root.attachments = list;
        }
    }

    leftPadding: Kirigami.Units.smallSpacing
    rightPadding: Kirigami.Units.smallSpacing
    topPadding: Kirigami.Units.smallSpacing
    bottomPadding: Kirigami.Units.smallSpacing

    background: Rectangle {
        color: Kirigami.Theme.backgroundColor
        Kirigami.Separator {
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.top
        }
    }

    contentItem: ColumnLayout {
        spacing: Kirigami.Units.smallSpacing

        // reply / edit banner
        RowLayout {
            visible: root.replyTo !== null || root.editing !== null
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.smallSpacing
            spacing: Kirigami.Units.largeSpacing

            Rectangle {
                Layout.fillHeight: true
                implicitWidth: 3
                radius: 1.5
                color: root.editing ? Kirigami.Theme.neutralTextColor : Style.accent
            }
            Kirigami.Icon {
                source: root.editing ? "document-edit" : "mail-reply-sender"
                implicitWidth: Kirigami.Units.iconSizes.small
                implicitHeight: implicitWidth
                color: root.editing ? Kirigami.Theme.neutralTextColor : Style.accent
            }
            ColumnLayout {
                Layout.fillWidth: true
                spacing: 0
                QQC2.Label {
                    Layout.fillWidth: true
                    font.weight: Font.DemiBold
                    font.pointSize: Style.smallPt
                    elide: Text.ElideRight
                    text: root.editing ? i18nc("@info", "Edit message")
                        : root.replyTo ? i18nc("@info %1 is a name", "Reply to %1",
                                               root.replyTo.author === Sigmo.aci ? i18nc("reply to yourself", "yourself") : root.replyTo.author_name)
                        : ""
                }
                QQC2.Label {
                    Layout.fillWidth: true
                    font.pointSize: Style.smallPt
                    color: Kirigami.Theme.disabledTextColor
                    elide: Text.ElideRight
                    maximumLineCount: 1
                    text: root.editing ? root.editing.body : root.replyTo ? (root.replyTo.body || i18n("Attachment")) : ""
                }
            }
            QQC2.ToolButton {
                implicitWidth: Style.touchTarget
                implicitHeight: Style.touchTarget
                icon.name: "dialog-close"
                display: QQC2.AbstractButton.IconOnly
                text: i18nc("@action:button", "Cancel")
                onClicked: root.cancel()
            }
        }

        // chosen attachments
        Flow {
            visible: root.attachments.length > 0
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.smallSpacing
            spacing: Kirigami.Units.smallSpacing
            Repeater {
                model: root.attachments
                delegate: Kirigami.Chip {
                    required property string modelData
                    required property int index
                    text: modelData.split("/").pop()
                    icon.name: "mail-attachment"
                    closable: true
                    checkable: false
                    onRemoved: {
                        let list = root.attachments.slice();
                        list.splice(index, 1);
                        root.attachments = list;
                    }
                }
            }
        }

        RowLayout {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing

            QQC2.ToolButton {
                Layout.alignment: Qt.AlignBottom
                visible: root.editing === null
                implicitWidth: Style.touchTarget
                implicitHeight: Style.touchTarget
                icon.name: "mail-attachment"
                display: QQC2.AbstractButton.IconOnly
                text: i18nc("@action:button", "Attach")
                QQC2.ToolTip.text: text
                QQC2.ToolTip.visible: hovered
                onClicked: fileDialog.open()
            }

            QQC2.ScrollView {
                Layout.fillWidth: true
                Layout.alignment: Qt.AlignVCenter
                Layout.leftMargin: root.editing ? Kirigami.Units.smallSpacing : 0
                Layout.maximumHeight: Kirigami.Units.gridUnit * 7
                QQC2.ScrollBar.horizontal.policy: QQC2.ScrollBar.AlwaysOff

                QQC2.TextArea {
                    id: field
                    placeholderText: i18nc("@info:placeholder", "Message")
                    wrapMode: TextEdit.Wrap
                    leftPadding: Kirigami.Units.largeSpacing
                    rightPadding: Kirigami.Units.largeSpacing
                    topPadding: Kirigami.Units.smallSpacing * 2
                    bottomPadding: Kirigami.Units.smallSpacing * 2
                    background: Rectangle {
                        radius: Math.min(height / 2, Kirigami.Units.gridUnit * 1.2)
                        color: Kirigami.ColorUtils.linearInterpolation(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.07)
                        border.width: field.activeFocus ? 1 : 0
                        border.color: Style.accent
                    }
                    Keys.onPressed: event => {
                        // Desktop habit: Enter sends, Shift+Enter breaks the line. On phones Enter is a newline.
                        if ((event.key === Qt.Key_Return || event.key === Qt.Key_Enter) && !Kirigami.Settings.isMobile
                                && !(event.modifiers & Qt.ShiftModifier)) {
                            root.send();
                            event.accepted = true;
                        } else if (event.key === Qt.Key_Escape && (root.editing || root.replyTo)) {
                            root.cancel();
                            event.accepted = true;
                        }
                    }
                    onTextChanged: {
                        if (text.length === 0 || root.editing)
                            return;
                        if (!typingTimer.announced) {
                            Sigmo.sendTyping(root.threadId, true);
                            typingTimer.announced = true;
                        }
                        typingTimer.restart();
                    }
                }
            }

            QQC2.AbstractButton {
                id: sendButton
                Layout.alignment: Qt.AlignBottom
                implicitWidth: Style.touchTarget
                implicitHeight: Style.touchTarget
                // Without text the button offers voice recording (placeholder until it is implemented).
                readonly property bool record: !root.canSend && !root.editing
                enabled: root.canSend || record
                text: root.editing ? i18nc("@action:button", "Save")
                    : record ? i18nc("@action:button", "Record voice message") : i18nc("@action:button", "Send")
                Accessible.name: text
                QQC2.ToolTip.text: text
                QQC2.ToolTip.visible: hovered && record
                onClicked: {
                    if (record)
                        applicationWindow().showPassiveNotification(i18n("Recording voice messages will come in a later version."));
                    else
                        root.send();
                }
                background: Rectangle {
                    radius: width / 2
                    color: sendButton.record ? (sendButton.pressed ? Kirigami.ColorUtils.linearInterpolation(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.2) : "transparent")
                         : !sendButton.enabled ? Kirigami.ColorUtils.linearInterpolation(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.12)
                         : sendButton.pressed ? Style.accentPressed : Style.accent
                }
                contentItem: Item {
                    Kirigami.Icon {
                        anchors.centerIn: parent
                        implicitWidth: Kirigami.Units.iconSizes.smallMedium
                        implicitHeight: implicitWidth
                        source: root.editing ? "dialog-ok-apply" : sendButton.record ? "audio-input-microphone" : "document-send"
                        color: sendButton.record ? Kirigami.Theme.textColor : sendButton.enabled ? Style.textOnAccent : Kirigami.Theme.disabledTextColor
                        isMask: true
                    }
                }
            }
        }
    }
}

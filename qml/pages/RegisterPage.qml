// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// Register this phone number as the main Signal device: number, captcha, code (SMS or call). Numbers with
// registration lock cannot be registered yet; the page says so instead of asking for the PIN.
Kirigami.ScrollablePage {
    id: page

    // phone | captcha | code
    property string step: "phone"
    property string phone
    property string code
    // The code was asked for by a call instead of an SMS
    property bool byCall: false
    // How the code comes: sms | voice | sms_first (a call was asked for, the server sends an SMS first) |
    // none (the number cannot receive SMS, a call has to be requested)
    property string codeVia: "sms"
    property bool busy: false
    property double now: Date.now()
    readonly property int voiceIn: Math.max(0, Math.ceil((Sigmo.voiceAvailableAt - now) / 1000))

    title: i18nc("@title", "Register")

    Component.onCompleted: Sigmo.resetRegistration()

    Timer {
        running: page.step === "code"
        interval: 1000
        repeat: true
        onTriggered: page.now = Date.now()
    }

    Connections {
        target: Sigmo
        function onRegistrationChanged() {
            page.busy = false;
            switch (Sigmo.registrationStep) {
            case "captcha_required": page.step = "captcha"; break;
            case "code_sent":
                page.codeVia = Sigmo.registrationInfo.transport === "voice" ? "voice"
                             : Sigmo.registrationInfo.voice_refused ? "sms_first" : "sms";
                page.step = "code";
                break;
            case "voice_available":
                if (Sigmo.registrationInfo.sms_unavailable)
                    page.codeVia = "none";
                page.step = "code";
                break;
            }
        }
        function onCaptchaTokenChanged() {
            if (Sigmo.captchaToken.length > 0 && page.step === "captcha")
                captchaField.text = Sigmo.captchaToken;
        }
    }

    function submitPhone(call) {
        phone = Sigmo.toE164(countryBox.currentValue, numberField.text);
        byCall = call;
        busy = true;
        Sigmo.resetRegistration();
        Sigmo.registerPrimary(phone, Sigmo.captchaToken, call ? "voice" : "sms");
    }
    function submitCaptcha() {
        Sigmo.handleCaptchaUrl(captchaField.text);
        busy = true;
        Sigmo.registerPrimary(phone, Sigmo.captchaToken, byCall ? "voice" : "sms");
    }
    function submitCode() {
        code = codeField.text.replace(/\D/g, "");
        busy = true;
        Sigmo.confirmCode(code);
    }

    function previewStep(arg) {
        numberField.text = arg === "landline" ? "0461 1234567" : "0151 23456789";
        if (arg === "phone")
            return true;
        if (arg === "captcha") {
            Sigmo.captchaToken = "";
            submitPhone(false);
            return true;
        }
        Sigmo.captchaToken = "signal-hcaptcha.preview-token";
        submitPhone(arg === "call");
        return true;
    }

    ColumnLayout {
        spacing: Kirigami.Units.largeSpacing

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: Sigmo.registrationStep === "failed"
            type: Kirigami.MessageType.Error
            text: {
                switch (Sigmo.registrationMessage) {
                case "registration_lock":
                    return i18n("This number has registration lock (a Signal PIN) turned on. Sigmo cannot restore it yet. Link Sigmo to your phone instead, or turn off registration lock in Signal on your phone and try again.");
                case "rate_limited":
                    return i18n("Too many attempts. Please wait a while and try again.");
                case "wrong code":
                    return i18n("The code is not correct.");
                case "verification session expired":
                    return i18n("The verification took too long. Please start again.");
                }
                return Sigmo.registrationMessage || i18n("Registration failed. Please try again.");
            }
        }

        // ---- phone number
        ColumnLayout {
            visible: page.step === "phone"
            Layout.fillWidth: true
            Layout.maximumWidth: Kirigami.Units.gridUnit * 24
            Layout.alignment: Qt.AlignHCenter
            spacing: Kirigami.Units.largeSpacing

            Kirigami.Heading {
                Layout.fillWidth: true
                level: 2
                wrapMode: Text.Wrap
                text: i18n("Your phone number")
            }
            QQC2.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: i18n("Signal sends a verification code to this number, by SMS or by a call that reads it to you.")
            }
            RowLayout {
                Layout.fillWidth: true
                QQC2.ComboBox {
                    id: countryBox
                    implicitHeight: Style.touchTarget
                    model: Sigmo.countryCodes()
                    textRole: "name"
                    valueRole: "code"
                    displayText: currentValue
                    Component.onCompleted: currentIndex = Math.max(0, indexOfValue(Sigmo.defaultCountryCode()))
                    delegate: QQC2.ItemDelegate {
                        required property var modelData
                        required property int index
                        width: ListView.view ? ListView.view.width : implicitWidth
                        text: modelData.name + "  " + modelData.code
                        highlighted: countryBox.highlightedIndex === index
                    }
                }
                QQC2.TextField {
                    id: numberField
                    Layout.fillWidth: true
                    implicitHeight: Style.touchTarget
                    placeholderText: i18nc("@info:placeholder", "Phone number")
                    inputMethodHints: Qt.ImhDialableCharactersOnly
                    onAccepted: if (text.length > 3) page.submitPhone(false)
                }
            }
            QQC2.Button {
                Layout.fillWidth: true
                implicitHeight: Style.touchTarget
                highlighted: true
                icon.name: "mail-message"
                enabled: numberField.text.replace(/\D/g, "").length > 3 && !page.busy
                text: i18nc("@action:button", "Code by SMS")
                onClicked: page.submitPhone(false)
            }
            QQC2.Button {
                Layout.fillWidth: true
                implicitHeight: Style.touchTarget
                icon.name: "call-start"
                enabled: numberField.text.replace(/\D/g, "").length > 3 && !page.busy
                text: i18nc("@action:button", "Code by call")
                onClicked: page.submitPhone(true)
            }
        }

        // ---- captcha
        ColumnLayout {
            visible: page.step === "captcha"
            Layout.fillWidth: true
            Layout.maximumWidth: Kirigami.Units.gridUnit * 24
            Layout.alignment: Qt.AlignHCenter
            spacing: Kirigami.Units.largeSpacing

            Kirigami.Heading {
                Layout.fillWidth: true
                level: 2
                wrapMode: Text.Wrap
                text: i18n("Confirm you are human")
            }
            QQC2.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                textFormat: Text.StyledText
                text: i18n("Signal asks for a captcha. Solve it in the browser. If Sigmo does not pick it up by itself, long-press <b>Open Signal</b> on the result page, copy the link and paste it below.")
            }
            QQC2.Button {
                Layout.fillWidth: true
                implicitHeight: Style.touchTarget
                icon.name: "internet-web-browser"
                text: i18nc("@action:button", "Open captcha in browser")
                onClicked: Qt.openUrlExternally(Sigmo.captchaUrl)
            }
            QQC2.TextField {
                id: captchaField
                Layout.fillWidth: true
                implicitHeight: Style.touchTarget
                placeholderText: "signalcaptcha://…"
                inputMethodHints: Qt.ImhNoAutoUppercase | Qt.ImhNoPredictiveText | Qt.ImhUrlCharactersOnly
                onAccepted: if (text.length > 10) page.submitCaptcha()
            }
            QQC2.Button {
                Layout.fillWidth: true
                implicitHeight: Style.touchTarget
                highlighted: true
                enabled: captchaField.text.length > 10 && !page.busy
                text: i18nc("@action:button", "Continue")
                onClicked: page.submitCaptcha()
            }
        }

        // ---- code
        ColumnLayout {
            visible: page.step === "code"
            Layout.fillWidth: true
            Layout.maximumWidth: Kirigami.Units.gridUnit * 24
            Layout.alignment: Qt.AlignHCenter
            spacing: Kirigami.Units.largeSpacing

            Kirigami.Heading {
                Layout.fillWidth: true
                level: 2
                wrapMode: Text.Wrap
                text: i18n("Enter the code")
            }
            QQC2.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: page.codeVia === "none"
                      ? i18n("%1 cannot receive SMS. Request a call instead: a voice reads the code to you.", Sigmo.formatPhone(page.phone))
                      : page.codeVia === "sms_first"
                      ? i18n("Signal sends the first code by SMS to %1. You can request a call once the countdown has run out.", Sigmo.formatPhone(page.phone))
                      : page.codeVia === "voice"
                        ? i18n("We are calling %1. A voice reads the code to you.", Sigmo.formatPhone(page.phone))
                        : i18n("We sent a code by SMS to %1.", Sigmo.formatPhone(page.phone))
            }
            QQC2.TextField {
                id: codeField
                Layout.fillWidth: true
                implicitHeight: Style.touchTarget * 1.2
                horizontalAlignment: Text.AlignHCenter
                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.8
                font.letterSpacing: Kirigami.Units.smallSpacing
                font.family: "monospace"
                placeholderText: "000000"
                maximumLength: 7
                inputMethodHints: Qt.ImhDigitsOnly
                onTextChanged: if (text.replace(/\D/g, "").length === 6 && !page.busy) page.submitCode()
            }
            QQC2.Button {
                Layout.fillWidth: true
                implicitHeight: Style.touchTarget
                highlighted: true
                enabled: codeField.text.replace(/\D/g, "").length === 6 && !page.busy
                text: i18nc("@action:button", "Verify")
                onClicked: page.submitCode()
            }
            QQC2.Button {
                Layout.fillWidth: true
                implicitHeight: Style.touchTarget
                icon.name: "call-start"
                enabled: Sigmo.voiceAvailableAt > 0 && page.voiceIn === 0 && !page.busy
                readonly property bool wanted: page.codeVia === "none" || page.codeVia === "sms_first"
                readonly property string countdown: Math.floor(page.voiceIn / 60) + ":" + String(page.voiceIn % 60).padStart(2, "0")
                highlighted: wanted
                flat: !wanted
                text: page.voiceIn > 0
                      ? (wanted ? i18n("Call me (%1)", countdown) : i18n("Call me instead (%1)", countdown))
                      : wanted ? i18n("Call me") : i18n("Call me instead")
                onClicked: {
                    page.busy = true;
                    Sigmo.registerPrimary(page.phone, Sigmo.captchaToken, "voice");
                }
            }
            QQC2.Button {
                Layout.alignment: Qt.AlignHCenter
                flat: true
                text: i18nc("@action:button", "Wrong number?")
                onClicked: {
                    Sigmo.resetRegistration();
                    page.step = "phone";
                }
            }
        }

        QQC2.BusyIndicator {
            Layout.alignment: Qt.AlignHCenter
            visible: page.busy
            running: visible
        }
    }
}

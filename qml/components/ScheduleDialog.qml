// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.sigmo.models
import org.sigmo.ui

// When to send a message later: a few suggestions (in an hour, this evening, tomorrow morning) or a day and time of
// the user's choice. Also used to move a scheduled message to another time (`at` set before opening).
Kirigami.Dialog {
    id: root

    // Start value of the own choice (ms since epoch); 0: in an hour.
    property real at: 0

    signal chosen(real at)

    title: i18nc("@title:dialog", "Schedule message")
    preferredWidth: Kirigami.Units.gridUnit * 20
    padding: Kirigami.Units.largeSpacing
    standardButtons: Kirigami.Dialog.Cancel

    // Full hour at least 30 minutes ahead.
    function nextHour(now) {
        const d = new Date(now.getTime() + 90 * 60000);
        d.setMinutes(0, 0, 0);
        return d;
    }
    function dayAt(now, days, hour) {
        const d = new Date(now);
        d.setDate(d.getDate() + days);
        d.setHours(hour, 0, 0, 0);
        return d;
    }
    // [{label, at}] that lie in the future, as Signal offers them.
    function suggestions() {
        const now = new Date();
        const list = [{ label: i18nc("schedule suggestion", "Later today"), at: nextHour(now) }];
        const evening = dayAt(now, 0, 18);
        if (evening.getTime() - now.getTime() > 60 * 60000 && evening.getTime() > list[0].at.getTime())
            list.push({ label: i18nc("schedule suggestion", "This evening"), at: evening });
        list.push({ label: i18nc("schedule suggestion", "Tomorrow morning"), at: dayAt(now, 1, 8) });
        return list.filter(s => s.at.getTime() > now.getTime());
    }
    function chosenDate() {
        const d = dayAt(new Date(), day.currentIndex, hour.value);
        d.setMinutes(minute.value);
        return d;
    }
    function choose(d) {
        root.chosen(d.getTime());
        root.close();
    }

    onOpened: {
        quick.model = at > 0 ? [] : suggestions();
        const start = at > 0 ? new Date(at) : nextHour(new Date());
        const today = new Date();
        today.setHours(0, 0, 0, 0);
        const midnight = new Date(start);
        midnight.setHours(0, 0, 0, 0);
        day.currentIndex = Math.max(0, Math.min(day.count - 1, Math.round((midnight - today) / 86400000)));
        hour.value = start.getHours();
        minute.value = start.getMinutes() - start.getMinutes() % 5;
    }

    // The arrows of the time are tapped several times in a row: finger-sized, not Breeze's desktop size.
    component TimeSpinBox: QQC2.SpinBox {
        implicitHeight: Style.touchTarget
        up.indicator.implicitWidth: Style.touchTarget
        down.indicator.implicitWidth: Style.touchTarget
        wrap: true
        textFromValue: v => String(v).padStart(2, "0")
    }

    customFooterActions: [
        Kirigami.Action {
            text: i18nc("@action:button", "Schedule")
            icon.name: "chronometer"
            enabled: root.chosenDate().getTime() > Date.now()
            onTriggered: root.choose(root.chosenDate())
        }
    ]

    ColumnLayout {
        spacing: Kirigami.Units.smallSpacing

        Repeater {
            id: quick
            delegate: QQC2.ItemDelegate {
                id: suggestion
                required property var modelData
                Layout.fillWidth: true
                implicitHeight: Math.max(Style.touchTarget, implicitContentHeight + topPadding + bottomPadding)
                onClicked: root.choose(modelData.at)
                contentItem: RowLayout {
                    QQC2.Label {
                        Layout.fillWidth: true
                        text: suggestion.modelData.label
                    }
                    QQC2.Label {
                        text: Style.formatDayTime(suggestion.modelData.at.getTime())
                        color: Kirigami.Theme.disabledTextColor
                    }
                }
            }
        }
        Kirigami.Heading {
            Layout.topMargin: quick.count > 0 ? Kirigami.Units.largeSpacing : 0
            level: 4
            text: i18nc("@title schedule at a chosen time", "Choose a time")
        }
        QQC2.ComboBox {
            id: day
            Layout.fillWidth: true
            Accessible.name: i18nc("@label:listbox", "Day")
            // Today and the next four weeks.
            model: {
                const names = [];
                for (let i = 0; i < 29; ++i) {
                    const d = new Date();
                    d.setDate(d.getDate() + i);
                    names.push(i === 0 ? i18nc("schedule day", "Today") : i === 1 ? i18nc("schedule day", "Tomorrow")
                               : d.toLocaleDateString(Qt.locale(), "dddd, d. MMMM"));
                }
                return names;
            }
        }
        RowLayout {
            Layout.fillWidth: true
            TimeSpinBox {
                id: hour
                objectName: "scheduleHour"
                Accessible.name: i18nc("@label:spinbox", "Hour")
                from: 0
                to: 23
            }
            QQC2.Label {
                text: ":"
            }
            TimeSpinBox {
                id: minute
                objectName: "scheduleMinute"
                Accessible.name: i18nc("@label:spinbox", "Minute")
                from: 0
                to: 55
                stepSize: 5
            }
        }
        QQC2.Label {
            Layout.fillWidth: true
            visible: root.chosenDate().getTime() <= Date.now()
            wrapMode: Text.Wrap
            color: Kirigami.Theme.negativeTextColor
            text: i18nc("@info", "This time has already passed.")
        }
    }
}

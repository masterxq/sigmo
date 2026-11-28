// SPDX-License-Identifier: AGPL-3.0-or-later
pragma Singleton
import QtQuick
import org.kde.kirigami as Kirigami

// Shared colors and sizes. Outgoing bubbles use a fixed blue so chats look the same in every color scheme;
// everything else follows the Kirigami theme (light and dark).
QtObject {
    readonly property color accent: "#3a76f0"
    readonly property color accentPressed: "#2c5fcc"
    readonly property color textOnAccent: "white"
    readonly property color outgoingBubble: accent
    readonly property color outgoingText: "white"
    readonly property color outgoingSubtle: Qt.rgba(1, 1, 1, 0.78)
    readonly property real bubbleRadius: Kirigami.Units.gridUnit * 0.95
    readonly property real bubbleJoinRadius: Kirigami.Units.gridUnit * 0.25
    // Kirigami's small font may be defined in pixels only; keep a usable point size either way.
    readonly property real smallPt: Kirigami.Theme.smallFont.pointSize > 0
                                    ? Math.min(Kirigami.Theme.smallFont.pointSize, Kirigami.Theme.defaultFont.pointSize * 0.9)
                                    : Kirigami.Theme.defaultFont.pointSize * 0.85
    readonly property real touchTarget: Kirigami.Units.gridUnit * 2.5
    // Page headers: a row of touch targets with the tool bar's padding.
    readonly property real headerHeight: touchTarget + Kirigami.Units.smallSpacing * 2
    // Signal accepts edits and deletions for everyone this long after sending.
    readonly property real changeWindowMs: 24 * 3600 * 1000
    // The audio attachment that played last (only one plays at a time).
    property Item playingAudio: null
    readonly property var quickReactions: ["❤️", "👍", "👎", "😂", "😮", "😢"]

    function incomingBubble(theme) {
        return Kirigami.ColorUtils.linearInterpolation(theme.backgroundColor, theme.textColor, 0.075);
    }
    function subtle(theme) {
        return Kirigami.ColorUtils.linearInterpolation(theme.backgroundColor, theme.textColor, 0.6);
    }
    // Escapes text for StyledText and marks every occurrence of query (case-insensitive) in bold with the
    // given color; no links (search results).
    function highlight(text, query, color) {
        const esc = t => t.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
        if (!query)
            return esc(text).replace(/\n/g, "<br>");
        const lower = text.toLowerCase(), q = query.toLowerCase();
        let out = "", pos = 0;
        for (let i = lower.indexOf(q); i >= 0; i = lower.indexOf(q, pos)) {
            out += esc(text.substring(pos, i)) + "<b><u><font color=\"" + color + "\">" + esc(text.substring(i, i + q.length)) + "</font></u></b>";
            pos = i + q.length;
        }
        return (out + esc(text.substring(pos))).replace(/\n/g, "<br>");
    }
    // Escapes text for StyledText and turns URLs into links.
    function linkify(text) {
        let s = text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
        s = s.replace(/(https?:\/\/[^\s<]+[^\s<.,;:!?)\]'"])/g, '<a href="$1">$1</a>');
        return s.replace(/\n/g, "<br>");
    }
}

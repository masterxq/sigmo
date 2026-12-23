// SPDX-License-Identifier: AGPL-3.0-or-later
pragma Singleton
import QtQuick
import org.kde.kirigami as Kirigami
import org.sigmo.models

// Shared colors and sizes. Outgoing bubbles use a fixed blue so chats look the same in every color scheme;
// everything else follows the Kirigami theme (light and dark).
QtObject {
    readonly property bool dark: Kirigami.ColorUtils.brightnessForColor(Kirigami.Theme.backgroundColor) === Kirigami.ColorUtils.Dark
    // Areas with white text or symbols on them.
    readonly property color accent: "#3a76f0"
    readonly property color accentPressed: "#2c5fcc"
    readonly property color textOnAccent: "white"
    // Text and symbols in the accent on the background of the theme, also on a bubble or tinted with the accent:
    // the accent itself has too little contrast there in either scheme.
    readonly property color accentText: dark ? "#8db4ff" : "#2653b5"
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

    // Length of audio or a call as "m:ss", from an hour on "h:mm:ss".
    function formatDuration(ms) {
        const s = Math.max(0, Math.floor(ms / 1000));
        const m = Math.floor(s / 60);
        const ss = String(s % 60).padStart(2, "0");
        return m < 60 ? m + ":" + ss : Math.floor(m / 60) + ":" + String(m % 60).padStart(2, "0") + ":" + ss;
    }
    // What became of a call, the same in the chat and the call log: "Missed video call", "Call declined",
    // "Mia started a group call", ... c: {direction, outcome, video, group, creator} as in message.call.
    function callText(c) {
        const incoming = c.direction === "incoming";
        if (c.group)
            return groupCallText(c, incoming);
        switch (c.outcome) {
        case "accepted":
            return incoming ? (c.video ? i18n("Incoming video call") : i18n("Incoming call"))
                            : (c.video ? i18n("Outgoing video call") : i18n("Outgoing call"));
        case "missed":
            if (incoming)
                return c.video ? i18n("Missed video call") : i18n("Missed call");
            return c.video ? i18n("Unanswered video call") : i18n("Unanswered call");
        case "declined":
            if (incoming)
                return c.video ? i18n("Declined video call") : i18n("Declined call");
            return c.video ? i18n("Video call declined") : i18n("Call declined");
        case "busy":
            return incoming ? i18n("Missed call while you were in another call") : i18n("Line busy");
        case "failed":
            return c.video ? i18n("Video call failed") : i18n("Call failed");
        }
        return c.video ? i18n("Unanswered video call") : i18n("Unanswered call");
    }
    function groupCallText(c, incoming) {
        switch (c.outcome) {
        case "missed":
            return i18n("Missed group call");
        case "declined":
            return i18n("Declined group call");
        case "accepted":
            return incoming ? i18n("Group call") : i18n("You started a group call");
        }
        if (!c.creator)
            return i18n("Group call");
        return c.creator === Sigmo.aci ? i18n("You started a group call") : i18n("%1 started a group call", Sigmo.contactName(c.creator));
    }
    // A coming point in time (ms since epoch): "Today, 18:00", "Tomorrow, 08:00", else date and time.
    function formatDayTime(ms) {
        const d = new Date(ms);
        const days = Math.round((new Date(ms).setHours(0, 0, 0, 0) - new Date().setHours(0, 0, 0, 0)) / 86400000);
        const time = d.toLocaleTimeString(Qt.locale(), Locale.ShortFormat);
        if (days === 0)
            return i18nc("point in time today", "Today, %1", time);
        if (days === 1)
            return i18nc("point in time tomorrow", "Tomorrow, %1", time);
        return d.toLocaleString(Qt.locale(), Locale.ShortFormat);
    }
    function incomingBubble(theme) {
        return Kirigami.ColorUtils.linearInterpolation(theme.backgroundColor, theme.textColor, 0.075);
    }
    function subtle(theme) {
        return Kirigami.ColorUtils.linearInterpolation(theme.backgroundColor, theme.textColor, 0.6);
    }
    // Escapes text for StyledText and marks every occurrence of query (case-insensitive) in bold with the
    // given color; no links (search results).
    // Whether a file to send is a picture (by its name; one that cannot be decoded is shown as a file).
    function isPicture(path) {
        return /\.(jpe?g|png|webp|gif|bmp|heic|heif|avif)$/i.test(path);
    }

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
    // StyledText of a message: mentions ({start, length, aci} on "@Name") as links "mention:<aci>", text styles
    // ({start, length, style}: bold, italic, strikethrough, monospace, spoiler), URLs as links. Spoilers stay
    // covered (a link "spoiler:") until revealed.
    function richText(text, mentions, styles, revealed) {
        mentions = mentions || [];
        styles = styles || [];
        if (mentions.length === 0 && styles.length === 0)
            return linkify(text);
        const esc = t => t.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
        const n = text.length;
        const cuts = [0, n];
        for (const r of mentions.concat(styles))
            cuts.push(Math.max(0, Math.min(n, r.start)), Math.max(0, Math.min(n, r.start + r.length)));
        const points = Array.from(new Set(cuts)).sort((a, b) => a - b);
        let out = "";
        for (let i = 0; i + 1 < points.length; ++i) {
            const a = points[i], b = points[i + 1];
            const covers = r => r.start <= a && r.start + r.length >= b;
            const mention = mentions.find(covers);
            const st = styles.filter(covers).map(r => r.style);
            const seg = text.substring(a, b);
            let html;
            if (st.includes("spoiler") && !revealed)
                html = '<a href="spoiler:">' + seg.replace(/\S/g, "▒") + "</a>";
            else if (mention)
                html = '<a href="mention:' + mention.aci + '">' + esc(seg) + "</a>";
            else if (st.includes("monospace"))
                html = "<tt>" + esc(seg) + "</tt>";
            else
                html = linkify(seg);
            if (st.includes("bold") || mention)
                html = "<b>" + html + "</b>";
            if (st.includes("italic"))
                html = "<i>" + html + "</i>";
            if (st.includes("strikethrough"))
                html = "<s>" + html + "</s>";
            out += html;
        }
        return out.replace(/\n/g, "<br>");
    }
}

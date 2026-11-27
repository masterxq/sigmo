// SPDX-License-Identifier: AGPL-3.0-or-later
pragma Singleton
import QtQuick
import org.sigmo.models

// Texts for sync and connection state, shared by the chat list and the settings.
QtObject {
    // One entry of Sigmo.initialSync: {state, count, error, at}.
    function describe(entry) {
        switch (entry.state) {
        case "requested":
            return i18nc("sync state", "Asked your phone, waiting for the answer…");
        case "running":
            return entry.count > 0 ? i18nc("sync state", "Receiving… (%1)", entry.count) : i18nc("sync state", "Receiving…");
        case "done":
            return entry.at > 0 ? i18nc("sync state", "Received %1", Sigmo.formatDateTime(entry.at)) : i18nc("sync state", "Received");
        case "failed":
            return i18nc("sync state", "Failed: %1. Tap to try again.", entry.error || i18n("unknown error"));
        }
        return i18nc("sync state", "Not received yet. Tap to ask your phone.");
    }

    // Connection and fetching: state, last and next fetch, retry after an error.
    function connection() {
        const state = ({
            online: i18nc("connection", "Connected"),
            connecting: i18nc("connection", "Connecting…"),
            draining: i18nc("connection", "Fetching messages…"),
            offline: i18nc("connection", "Offline")
        })[Sigmo.connectionState] || Sigmo.connectionState;
        const lines = [Sigmo.connectionError ? i18nc("connection", "%1: %2", state, Sigmo.connectionError) : state];
        if ((Sigmo.lastSync || 0) > 0)
            lines.push(i18nc("connection", "Last fetched %1", Sigmo.formatDateTime(Sigmo.lastSync)));
        if ((Sigmo.retryAt || 0) > 0)
            lines.push(i18nc("connection", "Next try %1", Sigmo.formatDateTime(Sigmo.retryAt)));
        else if ((Sigmo.nextSync || 0) > 0)
            lines.push(i18nc("connection", "Next check %1", Sigmo.formatDateTime(Sigmo.nextSync)));
        if (Sigmo.fetchNow && !Sigmo.syncing)
            lines.push(i18nc("connection", "Tap to fetch now."));
        return lines.join("\n");
    }
}

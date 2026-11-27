// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import org.sigmo.models

// One running core command of a page: busy while it runs, then succeeded(data) or failed(error, text).
// Without handlesErrors the window shows failures (Sigmo.commandFailed); with it the page shows them itself.
QtObject {
    id: root

    property double commandId: -1
    readonly property bool busy: commandId >= 0
    property bool handlesErrors: false

    signal succeeded(var data)
    signal failed(string error, string text)

    function run(id) {
        commandId = id;
        if (handlesErrors && Sigmo.claim)
            Sigmo.claim(id);
    }

    readonly property Connections connections: Connections {
        target: Sigmo
        function onCommandFinished(id, ok, error, data) {
            if (id !== root.commandId)
                return;
            root.commandId = -1;
            if (ok)
                root.succeeded(data);
            else
                root.failed(error, Sigmo.errorText ? Sigmo.errorText("", error) : error);
        }
    }
}

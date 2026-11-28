// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick

// A popup (menu, sheet, dialog) that is built when it opens for the first time and then kept: a page builds faster
// without the popups it rarely shows. sourceComponent is the popup; open(), close() and opened act on it, load()
// returns it.
Loader {
    active: false
    readonly property bool opened: item ? item.opened : false

    // The popup, built if needed.
    function load() {
        active = true;
        return item;
    }
    function open() {
        load().open();
    }
    function close() {
        if (item)
            item.close();
    }
}

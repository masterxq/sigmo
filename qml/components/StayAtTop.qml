// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick

// Keeps a list at its beginning while rows appear or move there. A ListView otherwise stays with the row it shows
// first, so everything that arrives above it is out of sight. The view keeps its model.
QtObject {
    id: keeper

    required property ListView view
    property bool wanted: false
    // A heading that gets its height late (wrapped text) grows upwards, out of sight.
    readonly property real headerHeight: view.headerItem ? view.headerItem.height : 0
    onHeaderHeightChanged: {
        if (!view.moving && !view.dragging && view.contentY - view.originY <= headerHeight)
            restart();
    }

    function check() {
        if (view.atYBeginning && !view.moving && !view.dragging)
            wanted = true;
    }
    function settle() {
        if (!wanted)
            return;
        wanted = false;
        if (!view.dragging)
            view.positionViewAtBeginning();
    }
    function settleLater() {
        Qt.callLater(keeper.settle);
    }
    function restart() {
        wanted = true;
        settleLater();
    }

    // Not a Connections element: its functions ran in the context of the window here and did not find this object.
    Component.onCompleted: {
        const model = view.model;
        model.rowsAboutToBeInserted.connect(keeper.check);
        model.rowsInserted.connect(keeper.settleLater);
        model.rowsAboutToBeMoved.connect(keeper.check);
        model.rowsMoved.connect(keeper.settleLater);
        model.modelReset.connect(keeper.restart);
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Shapes
import org.kde.kirigami as Kirigami

// Delivery state of an outgoing message: pending (clock), sent (one tick), delivered (two ticks),
// read (two ticks on a filled circle), failed (exclamation).
Item {
    id: root
    property string status
    property color color: "white"

    implicitWidth: Math.round(Kirigami.Units.gridUnit * (status === "delivered" || status === "read" ? 1.05 : 0.75))
    implicitHeight: Math.round(Kirigami.Units.gridUnit * 0.75)

    readonly property real s: height

    // pending: small clock
    Loader {
        active: root.status === "pending"
        visible: active
        anchors.fill: parent
        sourceComponent: Shape {
            preferredRendererType: Shape.CurveRenderer
            ShapePath {
                strokeColor: root.color
                strokeWidth: 1.3
                fillColor: "transparent"
                capStyle: ShapePath.RoundCap
                PathAngleArc { centerX: root.s / 2; centerY: root.s / 2; radiusX: root.s / 2 - 1; radiusY: root.s / 2 - 1; startAngle: 0; sweepAngle: 360 }
            }
            ShapePath {
                strokeColor: root.color
                strokeWidth: 1.3
                fillColor: "transparent"
                capStyle: ShapePath.RoundCap
                PathPolyline { path: [Qt.point(root.s / 2, root.s * 0.25), Qt.point(root.s / 2, root.s / 2), Qt.point(root.s * 0.7, root.s * 0.62)] }
            }
        }
    }

    // ticks
    Repeater {
        model: root.status === "sent" ? 1 : (root.status === "delivered" || root.status === "read") ? 2 : 0
        Shape {
            required property int index
            x: index * root.s * 0.42
            width: root.s
            height: root.s
            preferredRendererType: Shape.CurveRenderer
            ShapePath {
                strokeColor: root.color
                strokeWidth: root.status === "read" ? 2 : 1.4
                fillColor: "transparent"
                capStyle: ShapePath.RoundCap
                joinStyle: ShapePath.RoundJoin
                PathPolyline {
                    path: [Qt.point(root.s * 0.1, root.s * 0.55), Qt.point(root.s * 0.38, root.s * 0.82), Qt.point(root.s * 0.92, root.s * 0.2)]
                }
            }
        }
    }

    Loader {
        active: root.status === "failed"
        visible: active
        anchors.centerIn: parent
        sourceComponent: Kirigami.Icon {
            width: Math.round(root.s * 1.2)
            height: width
            source: "data-error"
            color: Kirigami.Theme.negativeTextColor
            isMask: false
        }
    }
}

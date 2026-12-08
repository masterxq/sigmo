// SPDX-License-Identifier: AGPL-3.0-or-later
import QtQuick
import QtQuick.Shapes
import org.kde.kirigami as Kirigami

// Delivery state of an outgoing message: pending (clock), sent (one tick), delivered (two ticks),
// read (two ticks cut out of filled circles), failed (exclamation).
Item {
    id: root
    property string status
    property color color: "white"

    readonly property int tickCount: status === "sent" ? 1 : (status === "delivered" || status === "read") ? 2 : 0
    // Read: each tick is cut out of a filled circle; the circles overlap only where no tick is.
    readonly property real step: status === "read" ? s * 0.8 : s * 0.42

    implicitWidth: Math.round(tickCount > 1 ? implicitHeight + step : implicitHeight)
    implicitHeight: Math.round(Kirigami.Units.gridUnit * 0.75)

    readonly property real s: height

    // The tick of a read message as a closed outline of half thickness h around the line a-b-c, mitred at b
    // (unit square), so that the odd-even fill cuts it out of the circle.
    function tickOutline(a, b, c, h) {
        function normal(p, q) {
            const dx = q.x - p.x, dy = q.y - p.y, l = Math.hypot(dx, dy);
            return Qt.point(-dy / l, dx / l);
        }
        function cross(p, d, q, e) {
            const t = ((q.x - p.x) * e.y - (q.y - p.y) * e.x) / (d.x * e.y - d.y * e.x);
            return Qt.point(p.x + t * d.x, p.y + t * d.y);
        }
        const n1 = normal(a, b), n2 = normal(b, c);
        const d1 = Qt.point(b.x - a.x, b.y - a.y), d2 = Qt.point(c.x - b.x, c.y - b.y);
        const side = sign => [Qt.point(a.x + sign * h * n1.x, a.y + sign * h * n1.y),
                              cross(Qt.point(a.x + sign * h * n1.x, a.y + sign * h * n1.y), d1,
                                    Qt.point(b.x + sign * h * n2.x, b.y + sign * h * n2.y), d2),
                              Qt.point(c.x + sign * h * n2.x, c.y + sign * h * n2.y)];
        const top = side(1), bottom = side(-1);
        return top.concat(bottom.reverse(), [top[0]]).map(p => Qt.point(p.x * root.s, p.y * root.s));
    }
    readonly property var readTick: tickOutline(Qt.point(0.25, 0.52), Qt.point(0.43, 0.70), Qt.point(0.76, 0.34), 0.075)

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

    // sent and delivered: plain ticks
    Repeater {
        model: root.status === "read" ? 0 : root.tickCount
        Shape {
            required property int index
            x: index * root.step
            width: root.s
            height: root.s
            preferredRendererType: Shape.CurveRenderer
            ShapePath {
                strokeColor: root.color
                strokeWidth: 1.4
                fillColor: "transparent"
                capStyle: ShapePath.RoundCap
                joinStyle: ShapePath.RoundJoin
                PathPolyline {
                    path: [Qt.point(root.s * 0.1, root.s * 0.55), Qt.point(root.s * 0.38, root.s * 0.82), Qt.point(root.s * 0.92, root.s * 0.2)]
                }
            }
        }
    }

    // read: ticks cut out of filled circles
    Repeater {
        model: root.status === "read" ? root.tickCount : 0
        Shape {
            required property int index
            x: index * root.step
            width: root.s
            height: root.s
            preferredRendererType: Shape.CurveRenderer
            ShapePath {
                strokeColor: "transparent"
                fillColor: root.color
                fillRule: ShapePath.OddEvenFill
                PathAngleArc { centerX: root.s / 2; centerY: root.s / 2; radiusX: root.s / 2; radiusY: root.s / 2; startAngle: 0; sweepAngle: 360 }
                PathPolyline { path: root.readTick }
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

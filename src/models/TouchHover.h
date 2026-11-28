// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>

// Touch leaves Qt Quick items "hovered": after a tap the control under the finger keeps hovered = true until the
// next pointer event elsewhere. Everything bound to hovered then sticks on a phone: tooltips (ToolTip.visible:
// hovered) pop up after their delay and cover menus, hover tints stay, Kirigami's passive notifications do not time
// out while "hovered". This filter ends the hover of every window when a touch sequence ends, as if a mouse had
// left the window; a mouse moving again hovers as before, so tooltips keep working with a mouse or touchpad.
class TouchHover : public QObject
{
    Q_OBJECT
public:
    // Installs the filter on the application once (later calls do nothing).
    static void install();

protected:
    bool eventFilter(QObject *watched, QEvent *event) override;

private:
    using QObject::QObject;
};

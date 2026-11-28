// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QList>
#include <QObject>
#include <QPointer>

class QQuickItem;
class QQuickWindow;
class QTouchEvent;

// Touch input in Qt Quick as a phone needs it, for every window of the application:
//
// - No hover left behind: after a tap the control under the finger keeps hovered = true until the next pointer event
//   elsewhere, so everything bound to hovered sticks (tooltips cover menus, hover tints stay, Kirigami's passive
//   notifications do not time out). When a touch sequence ends, the window gets a Leave event, as if a mouse had left
//   it; a mouse moving again hovers as before.
//
// - No focus by tap: a control with Qt::ClickFocus takes the focus on press. On a phone that closes the on-screen
//   keyboard while the finger is still down; the compositor resizes the window, the layout jumps, and the release
//   lands beside the button (confirming a dialog or sending took two taps). As in Android's touch mode, a tap moves
//   the focus only into text fields (they need it for the keyboard): during a touch the other items under the
//   finger lose Qt::ClickFocus and get it back when it ends. The keyboard stays until the action closes the field
//   (a dialog) or the user closes it. Keyboard focus (Tab) and mouse clicks work as before. Qt's own setting for
//   this, QStyleHints::setFocusOnTouchRelease(), is only on with the Android platform plugin and has no setter; it
//   would also only move the focus change to the release.
class TouchInput : public QObject
{
    Q_OBJECT
public:
    // Installs the filter on the application once (later calls do nothing).
    static void install();

protected:
    bool eventFilter(QObject *watched, QEvent *event) override;

private:
    using QObject::QObject;

    void touchBegan(QQuickWindow *window, QTouchEvent *event);
    void holdClickFocus(QQuickItem *item, const QPointF &scenePos);
    void touchEnded();

    struct Held {
        QPointer<QQuickItem> item;
        Qt::FocusPolicy policy;
    };
    // Items under the finger without their click focus during the current touch.
    QList<Held> m_held;
};

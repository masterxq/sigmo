// SPDX-License-Identifier: AGPL-3.0-or-later
#include "TouchInput.h"

#include <QCoreApplication>
#include <QEvent>
#include <QQuickItem>
#include <QQuickWindow>
#include <QTouchEvent>

void TouchInput::install()
{
    static TouchInput *filter = nullptr;
    if (filter || !QCoreApplication::instance())
        return;
    filter = new TouchInput(QCoreApplication::instance());
    QCoreApplication::instance()->installEventFilter(filter);
}

bool TouchInput::eventFilter(QObject *watched, QEvent *event)
{
    const auto type = event->type();
    if (type != QEvent::TouchBegin && type != QEvent::TouchEnd && type != QEvent::TouchCancel)
        return false;
    auto *window = qobject_cast<QQuickWindow *>(watched);
    if (!window)
        return false;
    if (type == QEvent::TouchBegin) {
        touchBegan(window, static_cast<QTouchEvent *>(event));
        return false;
    }
    // After the touch (and any mouse events synthesized from it) is delivered.
    QMetaObject::invokeMethod(
        window,
        [this, window] {
            touchEnded();
            QEvent leave(QEvent::Leave);
            QCoreApplication::sendEvent(window, &leave);
        },
        Qt::QueuedConnection);
    return false;
}

void TouchInput::touchBegan(QQuickWindow *window, QTouchEvent *event)
{
    // A touch still held (a second finger) keeps what the first one set up.
    if (!m_held.isEmpty() || event->points().isEmpty())
        return;
    holdClickFocus(window->contentItem(), event->points().constFirst().scenePosition());
}

// Every item under the finger that would take the focus on press, except text fields: which of them gets the press
// is up to Qt's delivery, and none but a text field shall take the focus.
void TouchInput::holdClickFocus(QQuickItem *item, const QPointF &scenePos)
{
    if (!item->isVisible())
        return;
    const bool inside = item->contains(item->mapFromScene(scenePos));
    if (!inside && item->clip())
        return;
    const Qt::FocusPolicy policy = item->focusPolicy();
    if (inside && (policy & Qt::ClickFocus) == Qt::ClickFocus && !(item->flags() & QQuickItem::ItemAcceptsInputMethod)) {
        m_held.append({item, policy});
        item->setFocusPolicy(Qt::FocusPolicy(policy & ~Qt::ClickFocus));
    }
    for (QQuickItem *child : item->childItems())
        holdClickFocus(child, scenePos);
}

void TouchInput::touchEnded()
{
    for (const Held &h : std::exchange(m_held, {})) {
        if (h.item)
            h.item->setFocusPolicy(h.policy);
    }
}

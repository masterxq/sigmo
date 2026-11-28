// SPDX-License-Identifier: AGPL-3.0-or-later
#include "TouchHover.h"

#include <QCoreApplication>
#include <QEvent>
#include <QQuickWindow>

void TouchHover::install()
{
    static TouchHover *filter = nullptr;
    if (filter || !QCoreApplication::instance())
        return;
    filter = new TouchHover(QCoreApplication::instance());
    QCoreApplication::instance()->installEventFilter(filter);
}

bool TouchHover::eventFilter(QObject *watched, QEvent *event)
{
    if (event->type() != QEvent::TouchEnd && event->type() != QEvent::TouchCancel)
        return false;
    auto *window = qobject_cast<QQuickWindow *>(watched);
    if (!window)
        return false;
    // After the touch (and any mouse events synthesized from it) is delivered.
    QMetaObject::invokeMethod(
        window,
        [window] {
            QEvent leave(QEvent::Leave);
            QCoreApplication::sendEvent(window, &leave);
        },
        Qt::QueuedConnection);
    return false;
}

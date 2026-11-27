// SPDX-License-Identifier: AGPL-3.0-or-later
#include "PhoneBookImageProvider.h"

#include "SigmoApi.h"
#include "platform/ContactDirectory.h"

#include <QCoreApplication>
#include <QThread>

PhoneBookImageProvider::PhoneBookImageProvider()
    : QQuickImageProvider(QQuickImageProvider::Image)
{
}

QImage PhoneBookImageProvider::requestImage(const QString &id, QSize *size, const QSize &requestedSize)
{
    QImage image;
    auto *api = SigmoApi::instance();
    if (api && QThread::currentThread() == QCoreApplication::instance()->thread())
        image = api->contacts()->phoneBookImage(id.section(QLatin1Char('/'), 0, 0));
    if (!image.isNull() && requestedSize.width() > 0 && requestedSize.height() > 0)
        image = image.scaled(requestedSize, Qt::KeepAspectRatioByExpanding, Qt::SmoothTransformation);
    if (size)
        *size = image.size();
    return image;
}

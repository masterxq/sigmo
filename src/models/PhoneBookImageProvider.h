// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QQuickImageProvider>

// "image://sigmo-phonebook/<e164>/<generation>": photo of a phone book entry. The address book lives in the
// GUI thread, so images using this provider must load synchronously (Image.asynchronous: false); requests
// from other threads get no image.
class PhoneBookImageProvider : public QQuickImageProvider
{
public:
    static constexpr const char *Id = "sigmo-phonebook";

    PhoneBookImageProvider();
    QImage requestImage(const QString &id, QSize *size, const QSize &requestedSize) override;
};

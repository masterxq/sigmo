// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <linauto-car/linauto-car.h>

#include <QJsonObject>

class ContactDirectory;
class CoreBackend;

// The chats on a car display through linauto (org.linauto.CarApp1): the list of chats and a chat with reply and
// mark as read. The car user interface draws the screens and applies the visibility settings of the phone; it calls
// only while a car is connected.
class CarDisplay : public Linauto::CarAppService
{
    Q_OBJECT
public:
    CarDisplay(CoreBackend *core, ContactDirectory *contacts, QObject *parent = nullptr);

    // Requests the bus name the desktop entry announces; false when it is taken.
    bool start();

protected:
    QVariantMap screen(const QString &path, const QVariantMap &context) override;
    QVariantMap activate(const QString &path, const QString &action, const QVariantMap &args) override;
    QVariantMap submitText(const QString &path, const QString &field, const QString &text) override;
    QString resolveConversation(const QString &conversationId) override;

private:
    QVariantMap chatList();
    QVariantMap chat(const QJsonObject &thread);
    // The thread of a chat path, a null object if there is none.
    QJsonObject threadOf(const QString &path) const;
    QString titleOf(const QJsonObject &thread) const;
    QString mentionName(const QString &aci) const;
    void markRead(const QString &thread);
    void onCoreEvent(const QString &type, const QJsonObject &payload);

    CoreBackend *m_core;
    ContactDirectory *m_contacts;
};

// SPDX-License-Identifier: AGPL-3.0-or-later
#include "CallInhibitor.h"

#include "log/LogCategories.h"
#include "sync/SyncPorts.h"

#include <KLocalizedString>

#include <QDBusMessage>
#include <QDBusPendingCallWatcher>
#include <QDBusPendingReply>
#include <QGuiApplication>

using namespace Qt::StringLiterals;

namespace
{
const QString ScreenSaverService = u"org.freedesktop.ScreenSaver"_s;
const QString ScreenSaverPath = u"/ScreenSaver"_s;
const QString ScreenSaverInterface = u"org.freedesktop.ScreenSaver"_s;
}

CallInhibitor::CallInhibitor(SleepControl *sleep, QObject *parent)
    : CallInhibitor(sleep, QDBusConnection::sessionBus(), parent)
{
}

CallInhibitor::CallInhibitor(SleepControl *sleep, const QDBusConnection &bus, QObject *parent)
    : QObject(parent)
    , m_sleep(sleep)
    , m_bus(bus)
{
}

CallInhibitor::~CallInhibitor()
{
    setKeepScreenOn(false);
}

void CallInhibitor::setKeepAwake(bool on)
{
    if (on == keepsAwake() || !m_sleep)
        return;
    qCInfo(lcCall) << (on ? "keeping the system awake for the call" : "system may sleep again");
    if (on)
        m_sleepBlocker = m_sleep->blockSleep(u"Call in progress"_s);
    else
        m_sleepBlocker.reset();
}

void CallInhibitor::setKeepScreenOn(bool on)
{
    if (on == m_screenWanted)
        return;
    m_screenWanted = on;
    if (on)
        inhibitScreen();
    else
        releaseScreen();
}

void CallInhibitor::inhibitScreen()
{
    if (m_cookie || m_screenPending || !m_bus.isConnected())
        return;
    m_screenPending = true;
    auto msg = QDBusMessage::createMethodCall(ScreenSaverService, ScreenSaverPath, ScreenSaverInterface, u"Inhibit"_s);
    const QString app = QGuiApplication::desktopFileName().isEmpty() ? u"Sigmo"_s : QGuiApplication::desktopFileName();
    // Shown by Plasma's power settings and battery applet.
    msg << app << i18nc("@info reason why the screen stays on", "Video call");
    auto *watcher = new QDBusPendingCallWatcher(m_bus.asyncCall(msg, 5000), this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this, [this](QDBusPendingCallWatcher *w) {
        w->deleteLater();
        m_screenPending = false;
        QDBusPendingReply<uint> reply = *w;
        if (reply.isError()) {
            qCWarning(lcCall) << "screen saver refused to keep the screen on:" << reply.error().message();
            return;
        }
        m_cookie = reply.value();
        qCInfo(lcCall) << "screen kept on for the video call";
        // Turned off while the answer was on its way.
        if (!m_screenWanted)
            releaseScreen();
    });
}

void CallInhibitor::releaseScreen()
{
    if (!m_cookie)
        return;
    auto msg = QDBusMessage::createMethodCall(ScreenSaverService, ScreenSaverPath, ScreenSaverInterface, u"UnInhibit"_s);
    msg << *m_cookie;
    m_cookie.reset();
    m_bus.call(msg, QDBus::NoBlock);
    qCInfo(lcCall) << "screen may turn off again";
}

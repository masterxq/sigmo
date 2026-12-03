// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QDBusConnection>
#include <QObject>

#include <memory>
#include <optional>

class SleepBlocker;
class SleepControl;

// What a call needs from the power management, through the standard interfaces only:
// - keepAwake: no suspend while it rings or runs (a logind "block" inhibitor from SleepControl)
// - keepScreenOn: the screen stays on and unlocked during a video call (org.freedesktop.ScreenSaver.Inhibit on the
//   session bus; PowerDevil holds the display for it, and drops the inhibition when Sigmo goes away)
// Earpiece or speaker, the proximity sensor and the lock screen are left to the platform.
class CallInhibitor : public QObject
{
    Q_OBJECT
public:
    // sleep may be null (no logind). bus defaults to the session bus; tests pass a private one.
    explicit CallInhibitor(SleepControl *sleep, QObject *parent = nullptr);
    CallInhibitor(SleepControl *sleep, const QDBusConnection &bus, QObject *parent = nullptr);
    ~CallInhibitor() override;

    void setKeepAwake(bool on);
    void setKeepScreenOn(bool on);
    bool keepsAwake() const { return bool(m_sleepBlocker); }
    // The screen saver granted the inhibition (cookie held).
    bool keepsScreenOn() const { return m_cookie.has_value(); }

private:
    void inhibitScreen();
    void releaseScreen();

    SleepControl *m_sleep;
    QDBusConnection m_bus;
    std::unique_ptr<SleepBlocker> m_sleepBlocker;
    bool m_screenWanted = false;
    bool m_screenPending = false;
    std::optional<uint> m_cookie;
};

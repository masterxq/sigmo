// SPDX-License-Identifier: AGPL-3.0-or-later
#include "NavigationTiming.h"

#include "log/LogCategories.h"

#include <QTimer>

NavigationTiming::NavigationTiming(QObject *parent)
    : QObject(parent)
{
}

NavigationTiming::~NavigationTiming()
{
    disconnectWindow();
}

void NavigationTiming::setWindow(QQuickWindow *window)
{
    if (m_window == window)
        return;
    if (m_phase != Phase::Idle)
        finish();
    m_window = window;
    Q_EMIT windowChanged();
}

bool NavigationTiming::enabled() const
{
    return m_window && lcPerf().isDebugEnabled();
}

void NavigationTiming::begin(const QString &what)
{
    if (m_phase != Phase::Idle)
        finish();
    if (!enabled())
        return;
    m_what = what;
    m_steps.clear();
    m_firstFrameMs = m_lastFrameMs = -1;
    m_longestGapMs = 0;
    m_frames = 0;
    m_slowGaps.clear();
    ++m_generation;
    m_phase = Phase::Working;
    m_armed = false;
    m_synced = false;
    m_timer.start();
    // The first frame that can show the work is the one whose animation step runs after it (GUI thread); with the
    // threaded render loop its synchronisation and swap happen on the render thread, in this order.
    m_connections << connect(m_window, &QQuickWindow::afterAnimating, this, &NavigationTiming::onAfterAnimating, Qt::DirectConnection);
    m_connections << connect(
        m_window, &QQuickWindow::afterSynchronizing, this,
        [this] {
            if (m_armed.load())
                m_synced.store(true);
        },
        Qt::DirectConnection);
    m_connections << connect(
        m_window, &QQuickWindow::frameSwapped, this,
        [this] {
            if (!m_synced.load())
                return;
            const qint64 ms = m_timer.elapsed();
            QMetaObject::invokeMethod(this, [this, ms] { onFrame(ms); }, Qt::QueuedConnection);
        },
        Qt::DirectConnection);
    // Ask for a frame: a page that changes nothing on screen would otherwise wait for the next input.
    m_window->update();
}

void NavigationTiming::step(const QString &name)
{
    if (m_phase == Phase::Working || m_phase == Phase::WaitFrame)
        m_steps << QStringLiteral("%1 %2").arg(name).arg(m_timer.elapsed());
}

void NavigationTiming::onAfterAnimating()
{
    if (m_phase != Phase::Working)
        return;
    m_phase = Phase::WaitFrame;
    m_armed.store(true);
}

void NavigationTiming::onFrame(qint64 ms)
{
    if (m_phase == Phase::WaitFrame) {
        m_phase = Phase::Settling;
        m_firstFrameMs = m_lastFrameMs = ms;
        QTimer::singleShot(m_settleMs, this, [this, generation = m_generation] {
            if (m_phase == Phase::Settling && m_generation == generation)
                finish();
        });
        return;
    }
    if (m_phase != Phase::Settling)
        return;
    if (ms > m_firstFrameMs + m_settleMs) {
        finish();
        return;
    }
    ++m_frames;
    // Three frames at 60 Hz.
    constexpr qint64 SlowGapMs = 50;
    if (ms - m_lastFrameMs > SlowGapMs)
        m_slowGaps << QStringLiteral("%1 at +%2").arg(ms - m_lastFrameMs).arg(m_lastFrameMs - m_firstFrameMs);
    m_longestGapMs = qMax(m_longestGapMs, ms - m_lastFrameMs);
    m_lastFrameMs = ms;
}

void NavigationTiming::finish()
{
    disconnectWindow();
    const QString steps = m_steps.isEmpty() ? QString() : QStringLiteral(" (%1)").arg(m_steps.join(QStringLiteral(", ")));
    if (m_firstFrameMs < 0)
        qCDebug(lcPerf).noquote() << QStringLiteral("%1: no frame after %2 ms%3").arg(m_what).arg(m_timer.elapsed()).arg(steps);
    else
        qCDebug(lcPerf).noquote() << QStringLiteral("%1: first frame after %2 ms%3, %4 frames in %5 ms after it, longest gap %6 ms%7")
                                         .arg(m_what)
                                         .arg(m_firstFrameMs)
                                         .arg(steps)
                                         .arg(m_frames)
                                         .arg(m_settleMs)
                                         .arg(m_longestGapMs)
                                         .arg(m_slowGaps.isEmpty() ? QString() : QStringLiteral(", slow: ") + m_slowGaps.join(QStringLiteral(", ")));
    m_phase = Phase::Idle;
}

void NavigationTiming::disconnectWindow()
{
    for (const auto &c : std::as_const(m_connections))
        disconnect(c);
    m_connections.clear();
    m_armed.store(false);
    m_synced.store(false);
}

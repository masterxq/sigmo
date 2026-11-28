// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QElapsedTimer>
#include <QList>
#include <QMetaObject>
#include <QObject>
#include <QPointer>
#include <QQuickWindow>
#include <QString>
#include <QStringList>

#include <atomic>

// How long a step of the navigation takes until it is on screen, for the log (category sigmo.perf, level debug).
// QML calls begin("open chat") before it builds a page and step("built") at points of interest; the line is written
// once the window has shown the first frame after the work and the frames of the following settle time (the page
// animation) are counted:
//
//   open chat: first frame after 212 ms (built 180), 15 frames in 500 ms after it, longest gap 48 ms, slow: 120 at +16
//
// Steps are times since begin(). A new begin() ends an open measurement early (written as it is). Without a window
// or with debug logging off nothing is measured.
class NavigationTiming : public QObject
{
    Q_OBJECT
    Q_PROPERTY(QQuickWindow *window READ window WRITE setWindow NOTIFY windowChanged)
    // Time after the first frame during which frames are counted (page animations), in ms.
    Q_PROPERTY(int settleMs MEMBER m_settleMs NOTIFY settleMsChanged)

public:
    explicit NavigationTiming(QObject *parent = nullptr);
    ~NavigationTiming() override;

    QQuickWindow *window() const { return m_window; }
    void setWindow(QQuickWindow *window);

    // True while debug logging of sigmo.perf is on; QML may skip its own work for the measurement otherwise.
    Q_INVOKABLE bool enabled() const;
    Q_INVOKABLE void begin(const QString &what);
    Q_INVOKABLE void step(const QString &name);

Q_SIGNALS:
    void windowChanged();
    void settleMsChanged();

private:
    enum class Phase { Idle, Working, WaitFrame, Settling };
    void onAfterAnimating();
    void onFrame(qint64 ms);
    void finish();
    void disconnectWindow();

    QPointer<QQuickWindow> m_window;
    QList<QMetaObject::Connection> m_connections;
    QElapsedTimer m_timer;
    Phase m_phase = Phase::Idle;
    QString m_what;
    QStringList m_steps;
    // Gaps between frames above 50 ms in the settle time, as "gap at +time" (time after the first frame).
    QStringList m_slowGaps;
    qint64 m_firstFrameMs = -1;
    qint64 m_lastFrameMs = -1;
    qint64 m_longestGapMs = 0;
    int m_frames = 0;
    int m_settleMs = 500;
    // Counts measurements, so that a settle timer of an earlier one does not end a later one.
    int m_generation = 0;
    // Set on the GUI thread once the work is done; read on the render thread.
    std::atomic<bool> m_armed = false;
    // Render thread: the frame that shows the work has been synchronised.
    std::atomic<bool> m_synced = false;
};

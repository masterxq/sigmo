// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>
#include <QPointer>
#include <QTimer>

#include <functional>
#include <memory>

class CoreBackend;
class QQmlApplicationEngine;
class QQuickWindow;

// Owns the window life cycle: the process keeps running in the background while the QML engine is created on demand
// and released some time after the window was closed.
class Application : public QObject
{
    Q_OBJECT
public:
    struct Ui {
        // Called with a fresh engine before the main component is loaded (register context objects etc.).
        std::function<void(QQmlApplicationEngine &)> prepare;
        // Module URI and type name of the main component, e.g. {"org.sigmo.ui", "Main"}.
        QString module;
        QString component;
    };

    Application(Ui ui, QObject *parent = nullptr);
    ~Application() override;

    bool windowVisible() const;
    // The main window while an engine exists, else nullptr.
    QQuickWindow *window() const;
    bool hasEngine() const;

    // Time the engine is kept after the window was closed, so reopening right away is instant.
    void setEngineGracePeriod(std::chrono::milliseconds period);
    // Destroys window and engine now, visible or not (on exit, so that pages save their state while the core runs).
    void releaseUi();

public Q_SLOTS:
    void showWindow();
    // Opens the window on the given thread ("c:<aci>", "g:<id>").
    void openThread(const QString &thread);

Q_SIGNALS:
    void windowVisibleChanged(bool visible);
    // Emitted after the main component exists; the UI side connects its own handlers.
    void windowCreated(QQuickWindow *window);

private:
    void createEngine();
    void releaseEngine();
    void onVisibilityChanged();

    Ui m_ui;
    std::unique_ptr<QQmlApplicationEngine> m_engine;
    QPointer<QQuickWindow> m_window;
    QTimer m_releaseTimer;
    bool m_visible = false;
    QString m_pendingThread;
};

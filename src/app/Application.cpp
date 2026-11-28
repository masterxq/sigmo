// SPDX-License-Identifier: AGPL-3.0-or-later
#include "Application.h"

#include <KWindowSystem>
#include <QElapsedTimer>
#include <QLoggingCategory>
#include <QMetaObject>
#include <QQmlApplicationEngine>
#include <QQuickWindow>

#ifdef __GLIBC__
#include <malloc.h>
#endif

#include "log/LogCategories.h"

using namespace std::chrono_literals;

Application::Application(Ui ui, QObject *parent)
    : QObject(parent)
    , m_ui(std::move(ui))
{
    m_releaseTimer.setSingleShot(true);
    m_releaseTimer.setInterval(2min);
    connect(&m_releaseTimer, &QTimer::timeout, this, &Application::releaseEngine);
}

Application::~Application()
{
    // The window reports itself hidden while the engine destroys it; by then the members it would touch are gone.
    if (m_window) {
        disconnect(m_window, nullptr, this, nullptr);
    }
    m_window = nullptr;
    m_engine.reset();
}

bool Application::windowVisible() const
{
    return m_visible;
}

QQuickWindow *Application::window() const
{
    return m_window;
}

bool Application::hasEngine() const
{
    return bool(m_engine);
}

void Application::setEngineGracePeriod(std::chrono::milliseconds period)
{
    m_releaseTimer.setInterval(period);
}

void Application::showWindow()
{
    m_releaseTimer.stop();
    if (!m_window) {
        createEngine();
    }
    if (!m_window) {
        return;
    }
    m_window->show();
    m_window->raise();
    KWindowSystem::activateWindow(m_window);

    if (!m_pendingThread.isEmpty()) {
        const QString thread = std::exchange(m_pendingThread, {});
        QMetaObject::invokeMethod(m_window, "openThread", Qt::QueuedConnection, Q_ARG(QVariant, thread));
    }
}

void Application::openThread(const QString &thread)
{
    m_pendingThread = thread;
    showWindow();
}

void Application::createEngine()
{
    qCDebug(lcApp) << "creating QML engine";
    QElapsedTimer timer;
    timer.start();
    m_engine = std::make_unique<QQmlApplicationEngine>();
    if (m_ui.prepare) {
        m_ui.prepare(*m_engine);
    }
    m_engine->loadFromModule(m_ui.module, m_ui.component);
    const auto roots = m_engine->rootObjects();
    m_window = roots.isEmpty() ? nullptr : qobject_cast<QQuickWindow *>(roots.first());
    if (!m_window) {
        qCCritical(lcApp) << "main component did not create a window";
        m_engine.reset();
        return;
    }
    qCDebug(lcPerf) << "window built in" << timer.elapsed() << "ms";
    if (lcPerf().isDebugEnabled()) {
        // Swapped on the render thread; the time is taken there.
        connect(
            m_window, &QQuickWindow::frameSwapped, this,
            [timer] { qCDebug(lcPerf) << "window: first frame after" << timer.elapsed() << "ms"; },
            static_cast<Qt::ConnectionType>(Qt::DirectConnection | Qt::SingleShotConnection));
    }
    connect(m_window, &QWindow::visibleChanged, this, &Application::onVisibilityChanged);
    // A component may already be visible after loading (Kirigami windows default to visible); take its state over
    // so that hiding it later is noticed.
    onVisibilityChanged();
}

void Application::onVisibilityChanged()
{
    const bool visible = m_window && m_window->isVisible();
    if (visible == m_visible) {
        return;
    }
    m_visible = visible;
    qCDebug(lcApp) << "window visible:" << visible;
    Q_EMIT windowVisibleChanged(visible);
    if (!visible) {
        m_releaseTimer.start();
    } else {
        m_releaseTimer.stop();
    }
}

void Application::releaseUi()
{
    m_releaseTimer.stop();
    if (!m_engine) {
        return;
    }
    if (m_window) {
        disconnect(m_window, nullptr, this, nullptr);
    }
    m_window = nullptr;
    m_visible = false;
    m_engine.reset();
}

void Application::releaseEngine()
{
    if (m_visible || !m_engine) {
        return;
    }
    qCDebug(lcApp) << "releasing QML engine while in background";
    m_window = nullptr;
    m_engine.reset();
    // Return freed heap pages of the engine to the system; QML and scene graph leave a large heap behind.
#ifdef __GLIBC__
    malloc_trim(0);
#endif
}

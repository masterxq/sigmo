// SPDX-License-Identifier: AGPL-3.0-or-later
// End-to-end test driver, loaded into a running Sigmo with QT_QPA_GENERIC_PLUGINS=sigmotest: object /SigmoTest
// (interface org.sigmo.Test) on the process's session bus. eval(js) evaluates JavaScript in the QML context of the
// window (JSON result), itemEval(name, js) in the scope of the visible item with that objectName, click(name)
// clicks the centre of the visible, enabled item with that objectName, grab(path) saves the window as PNG,
// saveSink(js, path) and saveItemSink(name, js, path) save the current frame of a QVideoSink, items() lists the
// visible named items. Not part of the program; only for tests/e2e.
#include <QDBusConnection>
#include <QGenericPlugin>
#include <QGuiApplication>
#include <QJsonDocument>
#include <QJsonValue>
#include <QQmlContext>
#include <QQmlEngine>
#include <QQmlExpression>
#include <QQuickItem>
#include <QQuickWindow>
#include <QTest>
#include <QTimer>
#include <QVideoFrame>
#include <QVideoSink>

namespace
{
QQuickWindow *window()
{
    for (QWindow *w : QGuiApplication::topLevelWindows())
        if (auto *q = qobject_cast<QQuickWindow *>(w); q && q->isVisible() && qmlContext(q))
            return q;
    return nullptr;
}

void collect(QQuickItem *item, QList<QQuickItem *> &out)
{
    if (!item || !item->isVisible())
        return;
    out.append(item);
    for (QQuickItem *c : item->childItems())
        collect(c, out);
}

QList<QQuickItem *> visibleItems(QQuickWindow *w)
{
    QList<QQuickItem *> out;
    if (w)
        collect(w->contentItem(), out);
    return out;
}

bool saveFrame(QQmlContext *context, QObject *scope, const QString &js, const QString &path)
{
    QQmlExpression expr(context, scope, js);
    auto *sink = qobject_cast<QVideoSink *>(expr.evaluate().value<QObject *>());
    if (!sink || !sink->videoFrame().isValid())
        return false;
    return sink->videoFrame().toImage().save(path);
}
}

class Driver : public QObject
{
    Q_OBJECT
    Q_CLASSINFO("D-Bus Interface", "org.sigmo.Test")
public:
    Driver()
    {
        QTimer::singleShot(0, this, [this] {
            QDBusConnection::sessionBus().registerObject(QStringLiteral("/SigmoTest"), this, QDBusConnection::ExportScriptableSlots);
        });
    }

public Q_SLOTS:
    Q_SCRIPTABLE QString eval(const QString &js)
    {
        QQuickWindow *w = window();
        if (!w)
            return QStringLiteral("{\"error\":\"no window\"}");
        QQmlExpression expr(qmlContext(w), w, js);
        bool undefined = false;
        QVariant v = expr.evaluate(&undefined);
        if (expr.hasError())
            return QJsonDocument(QJsonObject{{QStringLiteral("error"), expr.error().toString()}}).toJson(QJsonDocument::Compact);
        if (v.canConvert<QJSValue>())
            v = v.value<QJSValue>().toVariant();
        if (auto *o = v.value<QObject *>())
            v = o->objectName();
        return QJsonDocument(QJsonObject{{QStringLiteral("value"), QJsonValue::fromVariant(v)}}).toJson(QJsonDocument::Compact);
    }
    // As eval, in the scope of the visible item with that objectName.
    Q_SCRIPTABLE QString itemEval(const QString &name, const QString &js)
    {
        for (QQuickItem *i : visibleItems(window())) {
            if (i->objectName() != name)
                continue;
            QQmlExpression expr(qmlContext(i), i, js);
            QVariant v = expr.evaluate();
            if (expr.hasError())
                return QJsonDocument(QJsonObject{{QStringLiteral("error"), expr.error().toString()}}).toJson(QJsonDocument::Compact);
            if (v.canConvert<QJSValue>())
                v = v.value<QJSValue>().toVariant();
            return QJsonDocument(QJsonObject{{QStringLiteral("value"), QJsonValue::fromVariant(v)}}).toJson(QJsonDocument::Compact);
        }
        return QStringLiteral("{\"error\":\"no such item\"}");
    }
    Q_SCRIPTABLE bool click(const QString &name)
    {
        QQuickWindow *w = window();
        for (QQuickItem *i : visibleItems(w)) {
            if (i->objectName() != name || !i->isEnabled() || i->width() <= 0 || i->height() <= 0)
                continue;
            const QPoint pt = i->mapToScene(QPointF(i->width() / 2, i->height() / 2)).toPoint();
            QTest::mouseClick(w, Qt::LeftButton, {}, pt);
            return true;
        }
        return false;
    }
    Q_SCRIPTABLE bool grab(const QString &path)
    {
        QQuickWindow *w = window();
        return w && w->grabWindow().save(path);
    }
    // Saves the current frame of the QVideoSink that js evaluates to (e.g. Sigmo.call.remoteVideoSink).
    Q_SCRIPTABLE bool saveSink(const QString &js, const QString &path)
    {
        QQuickWindow *w = window();
        return w && saveFrame(qmlContext(w), w, js, path);
    }
    // As saveSink, js evaluated in the scope of the visible item with that objectName (e.g. "videoSink" of a
    // VideoOutput).
    Q_SCRIPTABLE bool saveItemSink(const QString &name, const QString &js, const QString &path)
    {
        for (QQuickItem *i : visibleItems(window()))
            if (i->objectName() == name)
                return saveFrame(qmlContext(i), i, js, path);
        return false;
    }
    Q_SCRIPTABLE QStringList items()
    {
        QStringList out;
        for (QQuickItem *i : visibleItems(window()))
            if (!i->objectName().isEmpty())
                out.append(i->objectName());
        return out;
    }
};

class SigmoTestPlugin : public QGenericPlugin
{
    Q_OBJECT
    Q_PLUGIN_METADATA(IID QGenericPluginFactoryInterface_iid FILE "sigmotest.json")
public:
    QObject *create(const QString &, const QString &) override
    {
        return new Driver;
    }
};

#include "sigmotest.moc"

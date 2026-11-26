// SPDX-License-Identifier: AGPL-3.0-or-later
#include "TrayIndicator.h"

#include "LauncherBadge.h"
#include "bridge/CoreBackend.h"

#include <KLocalizedString>
#include <KStatusNotifierItem>
#include <QAction>
#include <QDateTime>
#include <QJsonArray>
#include <QMenu>

using namespace Qt::StringLiterals;

TrayIndicator::TrayIndicator(CoreBackend *core, QObject *parent)
    : TrayIndicator(core, nullptr, parent)
{
}

TrayIndicator::TrayIndicator(CoreBackend *core, LauncherBadge *badge, QObject *parent)
    : QObject(parent)
    , m_core(core)
    , m_item(new KStatusNotifierItem(u"org.sigmo.Sigmo"_s, this))
    , m_badge(badge ? badge : new LauncherBadge(this))
{
    m_item->setCategory(KStatusNotifierItem::Communications);
    m_item->setTitle(u"Sigmo"_s);
    m_item->setIconByName(u"sigmo-symbolic"_s);
    m_item->setAttentionIconByName(u"sigmo-unread-symbolic"_s);
    m_item->setToolTipIconByName(u"org.sigmo.Sigmo"_s);
    m_item->setToolTipTitle(u"Sigmo"_s);
    connect(m_item, &KStatusNotifierItem::activateRequested, this, [this] {
        // KStatusNotifierItem::activate() turns NeedsAttention into Active; unread messages are still there.
        update();
        Q_EMIT activateRequested(m_item->providedToken());
    });
    m_openUnread = m_item->contextMenu()->addAction(QIcon::fromTheme(u"mail-unread"_s), i18nc("@action:inmenu", "Open Unread Chat"));
    connect(m_openUnread, &QAction::triggered, this, [this] {
        const QString thread = mostUnreadThread();
        if (thread.isEmpty()) {
            Q_EMIT activateRequested(m_item->providedToken());
        } else {
            Q_EMIT openThreadRequested(thread, m_item->providedToken());
        }
    });
    if (core) {
        connect(core, &CoreBackend::event, this, &TrayIndicator::handleCoreEvent);
    }
    update();
}

TrayIndicator::~TrayIndicator() = default;

int TrayIndicator::unreadCount() const
{
    return m_count;
}

KStatusNotifierItem *TrayIndicator::item() const
{
    return m_item;
}

QString TrayIndicator::mostUnreadThread() const
{
    if (!m_core) {
        return {};
    }
    const QJsonArray threads = m_core->query(QJsonObject{{u"q"_s, u"threads"_s}, {u"archived"_s, false}}).toArray();
    QString best;
    qint64 bestUnread = 0;
    qint64 bestTs = 0;
    for (const QJsonValue &v : threads) {
        const QJsonObject t = v.toObject();
        // Muted chats do not count towards the unread total either.
        const qint64 muted = t.value("muted_until"_L1).toInteger();
        if (muted < 0 || muted > QDateTime::currentMSecsSinceEpoch()) {
            continue;
        }
        const qint64 unread = t.value("unread"_L1).toInteger();
        const qint64 ts = t.value("last_ts"_L1).toInteger();
        if (unread > bestUnread || (unread == bestUnread && unread > 0 && ts > bestTs)) {
            best = t.value("id"_L1).toString();
            bestUnread = unread;
            bestTs = ts;
        }
    }
    return best;
}

void TrayIndicator::setUnreadCount(int count)
{
    count = std::max(0, count);
    if (count == m_count) {
        return;
    }
    m_count = count;
    update();
    Q_EMIT unreadCountChanged(count);
}

void TrayIndicator::handleCoreEvent(const QString &type, const QJsonObject &payload)
{
    if (type == "unread_total"_L1) {
        setUnreadCount(payload.value("count"_L1).toInt());
    }
}

void TrayIndicator::setProblem(const QString &text)
{
    if (text == m_problem) {
        return;
    }
    m_problem = text;
    update();
}

void TrayIndicator::update()
{
    m_openUnread->setEnabled(m_count > 0);
    m_item->setOverlayIconByName(m_problem.isEmpty() ? QString() : u"dialog-warning"_s);
    if (!m_problem.isEmpty()) {
        m_item->setStatus(KStatusNotifierItem::NeedsAttention);
        m_item->setToolTipSubTitle(m_problem);
    } else if (m_count > 0) {
        m_item->setStatus(KStatusNotifierItem::NeedsAttention);
        m_item->setToolTipSubTitle(i18np("%1 unread message", "%1 unread messages", m_count));
    } else {
        m_item->setStatus(KStatusNotifierItem::Passive);
        m_item->setToolTipSubTitle(i18n("No unread messages"));
    }
    m_badge->setCount(m_count);
}

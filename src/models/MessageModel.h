// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QAbstractListModel>
#include <QJsonObject>
#include <QVariantMap>

// Messages of one thread, newest first (row 0 is the newest; meant for a ListView with
// verticalLayoutDirection BottomToTop). Loads pages through query "messages" with before_id and follows
// message_new/message_updated/message_removed. Grouping and day separators are computed per row.
class MessageModel : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(QString thread READ thread WRITE setThread NOTIFY threadChanged)
    Q_PROPERTY(bool isGroup READ isGroup NOTIFY threadChanged)
    Q_PROPERTY(int count READ count NOTIFY countChanged)
    Q_PROPERTY(bool hasOlder READ hasOlder NOTIFY hasOlderChanged)
    Q_PROPERTY(QStringList typingNames READ typingNames NOTIFY typingChanged)
    Q_PROPERTY(qint64 newestIncomingTimestamp READ newestIncomingTimestamp NOTIFY countChanged)
    Q_PROPERTY(int pageSize MEMBER m_pageSize NOTIFY pageSizeChanged)

public:
    enum Roles {
        IdRole = Qt::UserRole + 1,
        AuthorRole,
        AuthorNameRole,
        OutgoingRole,
        TimestampRole,
        StatusRole,
        BodyRole,
        EditedRole,
        DeletedRole,
        KindRole,
        QuoteRole,
        ReactionsRole,
        AttachmentsRole,
        ExpiresInRole,
        FirstOfGroupRole,
        LastOfGroupRole,
        ShowDayRole,
        DayTextRole,
        TimeTextRole,
        AuthorColorRole,
        CanEditRole,
        CanDeleteForEveryoneRole,
        MessageRole,
    };
    Q_ENUM(Roles)

    explicit MessageModel(QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;
    bool canFetchMore(const QModelIndex &parent) const override;
    void fetchMore(const QModelIndex &parent) override;

    QString thread() const { return m_thread; }
    void setThread(const QString &thread);
    bool isGroup() const { return m_thread.startsWith(QLatin1String("g:")); }
    int count() const { return int(m_rows.size()); }
    bool hasOlder() const { return m_hasOlder; }
    QStringList typingNames() const;
    qint64 newestIncomingTimestamp() const;

    Q_INVOKABLE void loadOlder();
    Q_INVOKABLE QVariantMap get(int row) const;
    Q_INVOKABLE int indexOfId(qint64 id) const;
    // Finds the message (author, ts), loading older pages if needed (bounded). Returns the row or -1.
    Q_INVOKABLE int findMessage(const QString &author, qint64 ts);
    // Messages whose text contains `text` (case-insensitive), newest first, as [{id, author, ts}]. Uses the core's
    // query "search" when it has one; otherwise loads up to maxPages older pages and searches what is loaded.
    Q_INVOKABLE QVariantList search(const QString &text, int maxPages = 10);
    // Marks everything up to the newest incoming message as read.
    Q_INVOKABLE void markRead();

Q_SIGNALS:
    void threadChanged();
    void countChanged();
    void hasOlderChanged();
    void typingChanged();
    void pageSizeChanged();
    // A message arrived in this thread (incoming or sent from this or another device).
    void messageAdded(bool outgoing);

private:
    void reload();
    void onEvent(const QString &type, const QJsonObject &payload);
    bool sameGroup(const QVariantMap &newer, const QVariantMap &older) const;
    void touchNeighbours(int row);
    void setHasOlder(bool v);

    QString m_thread;
    QList<QVariantMap> m_rows;
    bool m_hasOlder = false;
    int m_pageSize = 40;
    qint64 m_lastMarked = 0;
};

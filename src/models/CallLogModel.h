// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QAbstractListModel>
#include <QHash>
#include <QJsonObject>
#include <QVariantMap>

// The call log, newest first: the messages of kind "call" of all chats (query "calls", pages by before_ts). Follows
// message_new/message_updated/message_removed of such messages; names and pictures come from the chats.
class CallLogModel : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(int count READ count NOTIFY countChanged)
    Q_PROPERTY(bool hasOlder READ hasOlder NOTIFY hasOlderChanged)

public:
    enum Roles {
        MessageIdRole = Qt::UserRole + 1,
        ThreadIdRole,
        CallIdRole,
        TitleRole,
        AvatarRole,
        // The other side called.
        IncomingRole,
        VideoRole,
        // accepted, declined, missed, busy, unanswered, failed
        OutcomeRole,
        DurationRole,
        TimestampRole,
        TimeTextRole,
        GroupRole,
    };
    Q_ENUM(Roles)

    explicit CallLogModel(QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    int count() const { return int(m_rows.size()); }
    bool hasOlder() const { return m_hasOlder; }

    Q_INVOKABLE void reload();
    Q_INVOKABLE void loadOlder();
    // Call ids of all rows (for deleting everything shown).
    Q_INVOKABLE QStringList callIds() const;

Q_SIGNALS:
    void countChanged();
    void hasOlderChanged();

private:
    void onEvent(const QString &type, const QJsonObject &payload);
    // The chat of a row with names resolved, cached until names change.
    QVariantMap threadOf(const QString &thread) const;
    int rowOfId(qint64 id) const;
    void setHasOlder(bool hasOlder);

    QList<QVariantMap> m_rows;
    bool m_hasOlder = false;
    mutable QHash<QString, QVariantMap> m_threads;
};

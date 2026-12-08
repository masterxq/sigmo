// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QAbstractListModel>
#include <QTimer>
#include <QVariantMap>

// Messages of all chats that contain a text (query "search"), newest first, for the search in the chat list. A row
// has the roles of a chat list row (ThreadDelegate): the chat's title and picture, the author, and as snippet the
// part of the message around the hit, with names for mentions.
class MessageSearchModel : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(QString filterText READ filterText WRITE setFilterText NOTIFY filterTextChanged)
    Q_PROPERTY(int count READ count NOTIFY countChanged)

public:
    enum Roles {
        MessageIdRole = Qt::UserRole + 1,
        ThreadIdRole,
        KindRole,
        TitleRole,
        AvatarRole,
        AuthorRole,
        AuthorNameRole,
        TimestampRole,
        TimeTextRole,
        SnippetRole,
        // Constant roles a chat list row expects.
        UnreadRole,
        MutedRole,
        DraftRole,
        TypingRole,
        BlockedRole,
        LeftRole,
        LastStatusRole,
        LastCallRole,
    };
    Q_ENUM(Roles)

    // Shorter texts match nearly every message and make the core read all of them.
    static constexpr int MinLength = 2;
    static constexpr int Limit = 100;

    explicit MessageSearchModel(QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    QString filterText() const { return m_filter; }
    // Searches shortly after the last change (typing).
    void setFilterText(const QString &text);
    int count() const { return int(m_rows.size()); }

    Q_INVOKABLE void reload();
    Q_INVOKABLE QVariantMap get(int row) const;

    // The part of text to show for a hit of needle: from a little before the hit (at a word start, with "…"),
    // on one line.
    static QString excerpt(const QString &text, const QString &needle);

Q_SIGNALS:
    void filterTextChanged();
    void countChanged();

private:
    QList<QVariantMap> m_rows;
    QString m_filter;
    QTimer m_delay;
};

// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QAbstractListModel>
#include <QSet>
#include <QJsonObject>
#include <QQmlParserStatus>
#include <QVariantMap>

// Conversations, newest activity first. Loads through query "threads" and follows thread_updated,
// thread_removed and typing events. With a filter text it searches all chats, archived ones included.
class ThreadListModel : public QAbstractListModel, public QQmlParserStatus
{
    Q_OBJECT
    Q_INTERFACES(QQmlParserStatus)
    Q_PROPERTY(bool archived READ archived WRITE setArchived NOTIFY archivedChanged)
    Q_PROPERTY(QString filterText READ filterText WRITE setFilterText NOTIFY filterTextChanged)
    Q_PROPERTY(int count READ count NOTIFY countChanged)
    // Number of threads in the other list (archived ones when archived == false).
    Q_PROPERTY(int otherCount READ otherCount NOTIFY otherCountChanged)
    // ACIs of the one-to-one chats in the list (search: these people need no extra contact row).
    Q_PROPERTY(QStringList contactAcis READ contactAcis NOTIFY countChanged)

public:
    enum Roles {
        ThreadIdRole = Qt::UserRole + 1,
        KindRole,
        TitleRole,
        AvatarRole,
        LastTimestampRole,
        LastSnippetRole,
        LastAuthorRole,
        UnreadRole,
        MutedUntilRole,
        MutedRole,
        ArchivedRole,
        DraftRole,
        TypingRole,
        BlockedRole,
        LeftRole,
        MemberCountRole,
        TimeTextRole,
        ColorRole,
        ThreadRole,
        LastAuthorAciRole,
        LastFromSelfRole,
        // Delivery state of the last message when it is our own (pending, sent, delivered, read, failed), else empty.
        LastStatusRole,
        // The call when the last entry is one (message.call), else null.
        LastCallRole,
    };
    Q_ENUM(Roles)

    explicit ThreadListModel(QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;
    void classBegin() override;
    void componentComplete() override {}

    bool archived() const { return m_archived; }
    void setArchived(bool archived);
    QString filterText() const { return m_filter; }
    void setFilterText(const QString &text);
    int count() const { return int(m_rows.size()); }
    int otherCount() const { return int(m_otherIds.size()); }
    QStringList contactAcis() const;

    Q_INVOKABLE void reload();
    Q_INVOKABLE int indexOf(const QString &threadId) const;
    Q_INVOKABLE QVariantMap get(int row) const;

Q_SIGNALS:
    void archivedChanged();
    void filterTextChanged();
    void countChanged();
    void otherCountChanged();

private:
    void onEvent(const QString &type, const QJsonObject &payload);
    bool accepts(const QVariantMap &t) const;
    void upsert(const QVariantMap &t);
    void removeThread(const QString &id);
    void noteOther(const QString &id, bool inOther);

    QList<QVariantMap> m_rows;
    bool m_archived = false;
    QString m_filter;
    // Threads of the other list (archived when this one is not, and the other way round).
    QSet<QString> m_otherIds;
};

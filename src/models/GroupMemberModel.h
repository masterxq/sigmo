// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QAbstractListModel>
#include <QJsonObject>
#include <QVariantMap>

// Members, pending invitations and requests to join (invite link with approval) of one group (query "group");
// refreshes on group_updated.
class GroupMemberModel : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(QString group READ group WRITE setGroup NOTIFY groupChanged)
    Q_PROPERTY(QString title READ title NOTIFY loaded)
    Q_PROPERTY(QString description READ description NOTIFY loaded)
    Q_PROPERTY(QString avatar READ avatar NOTIFY loaded)
    Q_PROPERTY(QString inviteLink READ inviteLink NOTIFY loaded)
    Q_PROPERTY(bool iAmAdmin READ iAmAdmin NOTIFY loaded)
    Q_PROPERTY(int memberCount READ memberCount NOTIFY loaded)
    Q_PROPERTY(int pendingCount READ pendingCount NOTIFY loaded)
    Q_PROPERTY(int requestingCount READ requestingCount NOTIFY loaded)
    Q_PROPERTY(QStringList memberAcis READ memberAcis NOTIFY loaded)

public:
    enum Roles {
        AciRole = Qt::UserRole + 1,
        NameRole,
        RoleRole,
        IsAdminRole,
        PendingRole,
        AvatarRole,
        IsSelfRole,
        ColorRole,
        SubtitleRole,
        RequestingRole,
    };
    Q_ENUM(Roles)

    explicit GroupMemberModel(QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    QString group() const { return m_group; }
    void setGroup(const QString &group);
    QString title() const { return m_info.value(QStringLiteral("title")).toString(); }
    QString description() const { return m_info.value(QStringLiteral("description")).toString(); }
    QString avatar() const { return m_info.value(QStringLiteral("avatar")).toString(); }
    QString inviteLink() const { return m_info.value(QStringLiteral("invite_link")).toString(); }
    bool iAmAdmin() const { return m_info.value(QStringLiteral("i_am_admin")).toBool(); }
    int memberCount() const { return m_memberCount; }
    int pendingCount() const { return m_pendingCount; }
    int requestingCount() const { return int(m_rows.size()) - m_memberCount - m_pendingCount; }
    QStringList memberAcis() const;

    Q_INVOKABLE void reload();
    // The row of a member or invitation as a map with the role names as keys; empty when aci is neither (any more).
    Q_INVOKABLE QVariantMap member(const QString &aci) const;

Q_SIGNALS:
    void groupChanged();
    void loaded();

private:
    void onEvent(const QString &type, const QJsonObject &payload);

    QString m_group;
    QVariantMap m_info;
    QList<QVariantMap> m_rows; // members first (admins first), then pending, then requesting
    int m_memberCount = 0;
    int m_pendingCount = 0;
};

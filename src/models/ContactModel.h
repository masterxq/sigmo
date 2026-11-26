// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QAbstractListModel>
#include <QSet>
#include <QVariantMap>

// Known contacts (query "contacts"), sorted by name, with an optional multi-selection for group creation
// and member invitations.
class ContactModel : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(QString filterText READ filterText WRITE setFilterText NOTIFY filterTextChanged)
    // Contacts to hide (e.g. existing group members).
    Q_PROPERTY(QStringList excluded READ excluded WRITE setExcluded NOTIFY excludedChanged)
    Q_PROPERTY(bool includeBlocked MEMBER m_includeBlocked NOTIFY includeBlockedChanged)
    Q_PROPERTY(QStringList selected READ selected NOTIFY selectedChanged)
    Q_PROPERTY(int count READ count NOTIFY countChanged)

public:
    enum Roles {
        AciRole = Qt::UserRole + 1,
        NameRole,
        NumberRole,
        UsernameRole,
        AvatarRole,
        BlockedRole,
        SelectedRole,
        ColorRole,
        SectionRole,
        SubtitleRole,
    };
    Q_ENUM(Roles)

    explicit ContactModel(QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    QString filterText() const { return m_filter; }
    void setFilterText(const QString &text);
    QStringList excluded() const { return m_excluded; }
    void setExcluded(const QStringList &list);
    QStringList selected() const;
    int count() const { return int(m_rows.size()); }

    Q_INVOKABLE void reload();
    Q_INVOKABLE void toggleSelected(const QString &aci);
    Q_INVOKABLE void clearSelection();
    Q_INVOKABLE QVariantMap get(int row) const;

Q_SIGNALS:
    void filterTextChanged();
    void excludedChanged();
    void includeBlockedChanged();
    void selectedChanged();
    void countChanged();

private:
    QList<QVariantMap> m_rows;
    QString m_filter;
    QStringList m_excluded;
    QSet<QString> m_selected;
    QStringList m_selectionOrder;
    bool m_includeBlocked = false;
};

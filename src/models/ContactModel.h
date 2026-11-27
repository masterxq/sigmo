// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QAbstractListModel>
#include <QQmlParserStatus>
#include <QSet>
#include <QVariantMap>

// Known contacts (query "contacts"), names and pictures completed from the phone book, sorted by name, with an optional multi-selection for group creation
// and member invitations.
class ContactModel : public QAbstractListModel, public QQmlParserStatus
{
    Q_OBJECT
    Q_INTERFACES(QQmlParserStatus)
    Q_PROPERTY(QString filterText READ filterText WRITE setFilterText NOTIFY filterTextChanged)
    // Contacts to hide (e.g. existing group members).
    Q_PROPERTY(QStringList excluded READ excluded WRITE setExcluded NOTIFY excludedChanged)
    Q_PROPERTY(bool includeBlocked MEMBER m_includeBlocked NOTIFY includeBlockedChanged)
    // Append phone book entries that are not Signal contacts (kind "phonebook", section "pb:<letter>").
    Q_PROPERTY(bool includePhoneBook MEMBER m_includePhoneBook NOTIFY includePhoneBookChanged)
    // Number of Signal contacts / phone book rows in the list.
    Q_PROPERTY(int contactCount READ contactCount NOTIFY countChanged)
    Q_PROPERTY(int phoneBookCount READ phoneBookCount NOTIFY countChanged)
    // Section of the first phone book row ("" if none), for a heading above it.
    Q_PROPERTY(QString firstPhoneBookSection READ firstPhoneBookSection NOTIFY countChanged)
    Q_PROPERTY(QStringList selected READ selected NOTIFY selectedChanged)
    Q_PROPERTY(int count READ count NOTIFY countChanged)
    // Signal contacts left out because nothing identifies them (no name, number or user name).
    Q_PROPERTY(int hiddenCount READ hiddenCount NOTIFY hiddenCountChanged)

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
        KindRole,
    };
    Q_ENUM(Roles)

    explicit ContactModel(QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;
    void classBegin() override;
    void componentComplete() override {}

    QString filterText() const { return m_filter; }
    void setFilterText(const QString &text);
    QStringList excluded() const { return m_excluded; }
    void setExcluded(const QStringList &list);
    QStringList selected() const;
    int count() const { return int(m_rows.size()); }
    int contactCount() const { return int(m_rows.size()) - m_phoneBookCount; }
    int phoneBookCount() const { return m_phoneBookCount; }
    int hiddenCount() const { return m_hiddenCount; }
    QString firstPhoneBookSection() const;

    Q_INVOKABLE void reload();
    Q_INVOKABLE void toggleSelected(const QString &aci);
    Q_INVOKABLE void clearSelection();
    Q_INVOKABLE QVariantMap get(int row) const;

Q_SIGNALS:
    void hiddenCountChanged();
    void filterTextChanged();
    void excludedChanged();
    void includeBlockedChanged();
    void includePhoneBookChanged();
    void selectedChanged();
    void countChanged();

private:
    QList<QVariantMap> m_rows;
    QString m_filter;
    QStringList m_excluded;
    QSet<QString> m_selected;
    QStringList m_selectionOrder;
    bool m_includeBlocked = false;
    bool m_includePhoneBook = false;
    int m_phoneBookCount = 0;
    int m_hiddenCount = 0;
};

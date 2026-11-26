// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QAbstractListModel>
#include <QQmlParserStatus>
#include <QSet>
#include <QVariantMap>

// Phone book entries (one row per number) for "New chat". Numbers that already belong to a Signal contact are
// left out by default; those appear in the contact list under their phone book name. Empty unless a phone book
// is attached to the Sigmo singleton and enabled.
class PhoneBookModel : public QAbstractListModel, public QQmlParserStatus
{
    Q_OBJECT
    Q_INTERFACES(QQmlParserStatus)
    Q_PROPERTY(QString filterText READ filterText WRITE setFilterText NOTIFY filterTextChanged)
    Q_PROPERTY(bool excludeSignalContacts READ excludeSignalContacts WRITE setExcludeSignalContacts NOTIFY excludeSignalContactsChanged)
    Q_PROPERTY(int count READ count NOTIFY countChanged)
    Q_PROPERTY(bool active READ active NOTIFY activeChanged)

public:
    enum Roles {
        NameRole = Qt::UserRole + 1,
        NumberRole,
        SubtitleRole,
        PhotoRole,
        SectionRole,
        ColorKeyRole,
    };
    Q_ENUM(Roles)

    explicit PhoneBookModel(QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;
    void classBegin() override;
    void componentComplete() override;

    QString filterText() const { return m_filter; }
    void setFilterText(const QString &text);
    bool excludeSignalContacts() const { return m_excludeSignal; }
    void setExcludeSignalContacts(bool exclude);
    int count() const { return int(m_rows.size()); }
    bool active() const { return m_active; }

    Q_INVOKABLE void reload();
    Q_INVOKABLE QVariantMap get(int row) const;

    // Phone book entries [{name, number, uri}] matching filter (name part or digits), without the given numbers.
    static QList<QVariantMap> collect(const QString &filter, const QSet<QString> &skipNumbers);
    // Numbers of all Signal contacts (blocked ones included) and the own number.
    static QSet<QString> signalNumbers();

Q_SIGNALS:
    void filterTextChanged();
    void excludeSignalContactsChanged();
    void countChanged();
    void activeChanged();

private:

    QList<QVariantMap> m_rows;
    QString m_filter;
    bool m_excludeSignal = true;
    bool m_active = false;
    bool m_complete = true;
};

// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QAbstractListModel>
#include <QJsonArray>
#include <QList>

class SigmoApi;

// The other devices in a group call (call_state "participants", docs/schnittstelle.md "Gruppenanrufe"), in the
// order they joined; Sigmo.call.participants. Rows keep their place while the call goes on (a tile keeps its video
// output): devices that left are removed, new ones inserted, changes come as dataChanged. Names and pictures come
// from the contacts (SigmoApi, phone book included) and follow their changes.
class CallParticipantModel : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(int count READ count NOTIFY countChanged)
    // demux id of the main speaker: the device that most recently became it (0 while nobody spoke).
    Q_PROPERTY(int mainSpeaker READ mainSpeaker NOTIFY mainSpeakerChanged)

public:
    enum Roles {
        DemuxIdRole = Qt::UserRole + 1,
        AciRole,
        NameRole,
        AvatarRole,
        // Microphone on, camera on, speaking now, sharing the screen.
        AudioRole,
        VideoRole,
        SpeakingRole,
        PresentingRole,
        MainSpeakerRole,
        AddedAtRole,
    };
    Q_ENUM(Roles)

    explicit CallParticipantModel(SigmoApi *api, QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    int count() const { return int(m_rows.size()); }
    int mainSpeaker() const { return int(m_mainSpeaker); }
    // demux ids in row order.
    QList<quint32> demuxIds() const;

    // Takes the participants of a call_state; an empty array clears the model.
    void update(const QJsonArray &participants);

Q_SIGNALS:
    void countChanged();
    void mainSpeakerChanged();

private:
    struct Row {
        quint32 demuxId = 0;
        QString aci;
        bool audio = true;
        bool video = false;
        bool speaking = false;
        bool presenting = false;
        qint64 speakerAt = 0;
        qint64 addedAt = 0;
        bool operator==(const Row &) const = default;
    };
    static Row rowFrom(const QJsonObject &o);
    qsizetype find(quint32 demuxId, qsizetype from) const;

    SigmoApi *m_api;
    QList<Row> m_rows;
    quint32 m_mainSpeaker = 0;
};

// SPDX-License-Identifier: AGPL-3.0-or-later
#include "CallParticipantModel.h"

#include "SigmoApi.h"

#include <QJsonObject>

#include <algorithm>

using namespace Qt::StringLiterals;

CallParticipantModel::CallParticipantModel(SigmoApi *api, QObject *parent)
    : QAbstractListModel(parent)
    , m_api(api)
{
    connect(m_api, &SigmoApi::contactsChanged, this, [this] {
        if (!m_rows.isEmpty())
            Q_EMIT dataChanged(index(0), index(count() - 1), {NameRole, AvatarRole});
    });
}

int CallParticipantModel::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : count();
}

QVariant CallParticipantModel::data(const QModelIndex &index, int role) const
{
    if (!index.isValid() || index.row() >= count())
        return {};
    const Row &r = m_rows.at(index.row());
    switch (role) {
    case DemuxIdRole:
        return int(r.demuxId);
    case AciRole:
        return r.aci;
    case Qt::DisplayRole:
    case NameRole:
        return m_api->displayName(r.aci);
    case AvatarRole:
        return m_api->contactAvatar(r.aci);
    case AudioRole:
        return r.audio;
    case VideoRole:
        return r.video;
    case SpeakingRole:
        return r.speaking;
    case PresentingRole:
        return r.presenting;
    case MainSpeakerRole:
        return m_mainSpeaker != 0 && r.demuxId == m_mainSpeaker;
    case AddedAtRole:
        return r.addedAt;
    }
    return {};
}

QHash<int, QByteArray> CallParticipantModel::roleNames() const
{
    return {{DemuxIdRole, "demuxId"},   {AciRole, "aci"},         {NameRole, "name"},
            {AvatarRole, "avatar"},     {AudioRole, "audio"},     {VideoRole, "video"},
            {SpeakingRole, "speaking"}, {PresentingRole, "presenting"}, {MainSpeakerRole, "mainSpeaker"},
            {AddedAtRole, "addedAt"}};
}

QList<quint32> CallParticipantModel::demuxIds() const
{
    QList<quint32> ids;
    ids.reserve(m_rows.size());
    for (const Row &r : m_rows)
        ids.append(r.demuxId);
    return ids;
}

CallParticipantModel::Row CallParticipantModel::rowFrom(const QJsonObject &o)
{
    Row r;
    r.demuxId = quint32(o.value(u"demux_id").toInteger());
    r.aci = o.value(u"aci").toString();
    r.audio = o.value(u"audio").toBool(true);
    r.video = o.value(u"video").toBool();
    r.speaking = o.value(u"speaking").toBool();
    r.presenting = o.value(u"presenting").toBool();
    r.speakerAt = o.value(u"speaker_at").toInteger();
    r.addedAt = o.value(u"added_at").toInteger();
    return r;
}

qsizetype CallParticipantModel::find(quint32 demuxId, qsizetype from) const
{
    for (qsizetype i = from; i < m_rows.size(); ++i) {
        if (m_rows.at(i).demuxId == demuxId)
            return i;
    }
    return -1;
}

void CallParticipantModel::update(const QJsonArray &participants)
{
    QList<Row> rows;
    rows.reserve(participants.size());
    for (const QJsonValue &v : participants) {
        const Row r = rowFrom(v.toObject());
        // A device is listed once.
        if (r.demuxId != 0 && std::none_of(rows.cbegin(), rows.cend(), [&r](const Row &o) { return o.demuxId == r.demuxId; }))
            rows.append(r);
    }
    const int countBefore = count();
    const quint32 speakerBefore = m_mainSpeaker;

    // Devices that left.
    for (qsizetype i = m_rows.size() - 1; i >= 0; --i) {
        const quint32 id = m_rows.at(i).demuxId;
        if (std::none_of(rows.cbegin(), rows.cend(), [id](const Row &r) { return r.demuxId == id; })) {
            beginRemoveRows({}, int(i), int(i));
            m_rows.removeAt(i);
            endRemoveRows();
        }
    }
    // The new order: rows move, arrive or change in place.
    for (qsizetype i = 0; i < rows.size(); ++i) {
        const Row &r = rows.at(i);
        const qsizetype at = find(r.demuxId, i);
        if (at < 0) {
            beginInsertRows({}, int(i), int(i));
            m_rows.insert(i, r);
            endInsertRows();
            continue;
        }
        if (at != i) {
            beginMoveRows({}, int(at), int(at), {}, int(i));
            m_rows.move(at, i);
            endMoveRows();
        }
        if (!(m_rows.at(i) == r)) {
            m_rows[i] = r;
            Q_EMIT dataChanged(index(int(i)), index(int(i)));
        }
    }

    // The main speaker: the device that most recently became it.
    m_mainSpeaker = 0;
    qint64 latest = 0;
    for (const Row &r : std::as_const(m_rows)) {
        if (r.speakerAt > latest) {
            latest = r.speakerAt;
            m_mainSpeaker = r.demuxId;
        }
    }
    if (m_mainSpeaker != speakerBefore) {
        for (qsizetype i = 0; i < m_rows.size(); ++i) {
            const quint32 id = m_rows.at(i).demuxId;
            if (id == m_mainSpeaker || id == speakerBefore)
                Q_EMIT dataChanged(index(int(i)), index(int(i)), {MainSpeakerRole});
        }
        Q_EMIT mainSpeakerChanged();
    }
    if (count() != countBefore)
        Q_EMIT countChanged();
}

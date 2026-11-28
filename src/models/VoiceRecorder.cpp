// SPDX-License-Identifier: AGPL-3.0-or-later
#include "VoiceRecorder.h"

#include "SigmoApi.h"
#include "bridge/CoreBackend.h"
#include "log/LogCategories.h"

#include <KLocalizedString>
#include <QAudioBuffer>
#include <QAudioBufferInput>
#include <QAudioDevice>
#include <QAudioInput>
#include <QDateTime>
#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QJsonObject>
#include <QMediaCaptureSession>
#include <QMediaDevices>
#include <QMediaFormat>
#include <QMediaRecorder>
#include <QTimer>
#include <QUrl>
#include <QtMath>

namespace
{
// As Signal-Android (AudioCodec.java): AAC-LC, 44.1 kHz, mono. Signal records 32 kbit/s with the phone's encoder;
// FFmpeg's own AAC encoder needs a little more for the same quality.
constexpr int SampleRate = 44100;
constexpr int Channels = 1;
constexpr int BitRate = 48000;

// Test tone: 440 Hz in steps of 20 ms.
constexpr int ToneStepMs = 20;
constexpr double ToneHz = 440.0;

bool toneSource()
{
    return qEnvironmentVariable("SIGMO_VOICE_SOURCE") == QLatin1String("tone");
}
}

VoiceRecorder::VoiceRecorder(QObject *parent)
    : QObject(parent)
{
}

VoiceRecorder::~VoiceRecorder()
{
    if (m_active) {
        qCInfo(lcVoice) << "voice recording dropped";
        m_recorder->disconnect(this);
        m_recorder->stop();
        QFile::remove(m_path);
    }
}

bool VoiceRecorder::isActive() const
{
    return m_active;
}

qint64 VoiceRecorder::duration() const
{
    return m_duration;
}

QString VoiceRecorder::directory() const
{
    SigmoApi *api = SigmoApi::instance();
    CoreBackend *core = api ? api->core() : nullptr;
    const QString attachments = core ? core->query(QJsonObject{{QStringLiteral("q"), QStringLiteral("paths")}}).toObject().value(QLatin1String("attachments")).toString() : QString();
    if (attachments.isEmpty()) {
        return {};
    }
    const QString dir = attachments + QStringLiteral("/voice");
    if (!QDir().mkpath(dir)) {
        return {};
    }
    QFile::setPermissions(dir, QFileDevice::ReadOwner | QFileDevice::WriteOwner | QFileDevice::ExeOwner);
    return dir;
}

void VoiceRecorder::start()
{
    if (m_active) {
        return;
    }
    const QString dir = directory();
    if (dir.isEmpty()) {
        qCWarning(lcVoice) << "no directory for voice recordings";
        Q_EMIT failed(i18n("The recording cannot be stored."));
        return;
    }
    const bool tone = toneSource();
    if (!tone && QMediaDevices::audioInputs().isEmpty()) {
        qCWarning(lcVoice) << "no audio input";
        Q_EMIT failed(i18n("No microphone found."));
        return;
    }

    const QString stem = dir + QStringLiteral("/voice-") + QDateTime::currentDateTime().toString(QStringLiteral("yyyyMMdd-HHmmss"));
    m_path = stem + QStringLiteral(".aac");
    for (int i = 1; QFileInfo::exists(m_path); ++i) {
        m_path = stem + QStringLiteral("-%1.aac").arg(i);
    }
    // Created first for the permissions: the encoder truncates the file and keeps its mode.
    QFile file(m_path);
    if (!file.open(QIODevice::WriteOnly) || !file.setPermissions(QFileDevice::ReadOwner | QFileDevice::WriteOwner)) {
        qCWarning(lcVoice) << "cannot create the recording file:" << file.errorString();
        Q_EMIT failed(i18n("The recording cannot be stored."));
        return;
    }
    file.close();

    m_session = new QMediaCaptureSession(this);
    m_recorder = new QMediaRecorder(this);
    m_session->setRecorder(m_recorder);
    if (tone) {
        // The format travels with every buffer (an input created with a fixed format takes no buffers).
        m_toneInput = new QAudioBufferInput(this);
        m_session->setAudioBufferInput(m_toneInput);
        m_toneTimer = new QTimer(this);
        m_toneTimer->setInterval(ToneStepMs);
        connect(m_toneTimer, &QTimer::timeout, this, &VoiceRecorder::feedTone);
        m_toneFrames = 0;
    } else {
        m_input = new QAudioInput(QMediaDevices::defaultAudioInput(), this);
        m_session->setAudioInput(m_input);
    }
    QMediaFormat format(QMediaFormat::AAC);
    format.setAudioCodec(QMediaFormat::AudioCodec::AAC);
    m_recorder->setMediaFormat(format);
    m_recorder->setAudioSampleRate(SampleRate);
    m_recorder->setAudioChannelCount(Channels);
    m_recorder->setAudioBitRate(BitRate);
    m_recorder->setEncodingMode(QMediaRecorder::ConstantBitRateEncoding);
    m_recorder->setOutputLocation(QUrl::fromLocalFile(m_path));
    connect(m_recorder, &QMediaRecorder::recorderStateChanged, this, &VoiceRecorder::onStateChanged);
    connect(m_recorder, &QMediaRecorder::durationChanged, this, [this](qint64 ms) {
        if (ms != m_duration) {
            m_duration = ms;
            Q_EMIT durationChanged();
        }
    });
    connect(m_recorder, &QMediaRecorder::errorOccurred, this, [this](QMediaRecorder::Error, const QString &text) {
        qCWarning(lcVoice) << "recording failed:" << text;
        fail(i18n("Recording failed: %1", text));
    });

    m_end = End::None;
    m_duration = 0;
    m_active = true;
    Q_EMIT activeChanged();
    Q_EMIT durationChanged();
    qCInfo(lcVoice) << "voice recording started from" << (tone ? "test tone" : "microphone");
    m_recorder->record();
    if (m_toneTimer) {
        m_toneTimer->start();
    }
}

void VoiceRecorder::finish()
{
    if (!m_active || m_end != End::None) {
        return;
    }
    m_end = End::Keep;
    if (m_toneTimer) {
        m_toneTimer->stop();
    }
    m_recorder->stop();
    // Stopped before the recording got going: no state change follows.
    onStateChanged();
}

void VoiceRecorder::cancel()
{
    if (!m_active || m_end == End::Discard) {
        return;
    }
    qCInfo(lcVoice) << "voice recording cancelled";
    m_end = End::Discard;
    if (m_toneTimer) {
        m_toneTimer->stop();
    }
    m_recorder->stop();
    onStateChanged();
}

void VoiceRecorder::onStateChanged()
{
    if (!m_active || !m_recorder || m_recorder->recorderState() != QMediaRecorder::StoppedState || m_end == End::None) {
        return;
    }
    const End end = m_end;
    const QString path = m_path;
    const qint64 ms = m_duration;
    reset();
    const qint64 bytes = QFileInfo(path).size();
    if (end == End::Keep && ms >= MinimumMs && bytes > 0) {
        qCInfo(lcVoice) << "voice recording finished:" << ms << "ms," << bytes << "bytes";
        Q_EMIT finished(path, ms);
        return;
    }
    QFile::remove(path);
    if (end == End::Keep) {
        qCInfo(lcVoice) << "voice recording too short:" << ms << "ms";
        Q_EMIT tooShort();
    }
}

void VoiceRecorder::fail(const QString &message)
{
    if (!m_active) {
        return;
    }
    const QString path = m_path;
    reset();
    QFile::remove(path);
    Q_EMIT failed(message);
}

void VoiceRecorder::reset()
{
    if (m_recorder) {
        m_recorder->disconnect(this);
        if (m_recorder->recorderState() != QMediaRecorder::StoppedState) {
            m_recorder->stop();
        }
    }
    // Not deleted at once: reset() runs from the recorder's own signals.
    for (QObject *o : std::initializer_list<QObject *>{m_toneTimer, m_toneInput, m_input, m_recorder, m_session}) {
        if (o) {
            o->deleteLater();
        }
    }
    m_session = nullptr;
    m_recorder = nullptr;
    m_input = nullptr;
    m_toneInput = nullptr;
    m_toneTimer = nullptr;
    m_path.clear();
    m_end = End::None;
    m_active = false;
    Q_EMIT activeChanged();
    if (m_duration != 0) {
        m_duration = 0;
        Q_EMIT durationChanged();
    }
}

void VoiceRecorder::feedTone()
{
    QAudioFormat format;
    format.setSampleRate(SampleRate);
    format.setChannelCount(Channels);
    format.setSampleFormat(QAudioFormat::Int16);
    const int frames = SampleRate * ToneStepMs / 1000;
    QByteArray data(frames * int(sizeof(qint16)), Qt::Uninitialized);
    auto *samples = reinterpret_cast<qint16 *>(data.data());
    for (int i = 0; i < frames; ++i) {
        samples[i] = qint16(8000 * qSin(2 * M_PI * ToneHz * double(m_toneFrames + i) / SampleRate));
    }
    const QAudioBuffer buffer(data, format, m_toneFrames * 1000000 / SampleRate);
    if (m_toneInput->sendAudioBuffer(buffer)) {
        m_toneFrames += frames;
    }
}

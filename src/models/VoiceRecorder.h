// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QObject>
#include <QPointer>

class QAudioBufferInput;
class QAudioInput;
class QMediaCaptureSession;
class QMediaRecorder;
class QTimer;

// Records a voice message from the microphone into a file the way Signal-Android does (AAC-LC in an ADTS stream,
// 44.1 kHz, mono; MIME type audio/aac), which every Signal client plays. The file goes into "voice" below the core's
// attachments directory: the message keeps pointing at it, and the core removes it with the message.
//
// start() begins at once (no words lost while a finger is held down); finish() ends the recording and reports the
// file with finished(), unless it is shorter than MinimumMs; cancel() throws it away. A recorder that goes away
// while recording throws the recording away as well.
//
// Without a microphone at hand (tests, a PC without one) the environment variable SIGMO_VOICE_SOURCE=tone records a
// generated tone instead, through the same encoder; the audio devices are not touched then.
class VoiceRecorder : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool active READ isActive NOTIFY activeChanged)
    Q_PROPERTY(qint64 duration READ duration NOTIFY durationChanged)
public:
    // Recordings shorter than this are dropped (a slip of the finger, not a message).
    static constexpr qint64 MinimumMs = 1000;

    explicit VoiceRecorder(QObject *parent = nullptr);
    ~VoiceRecorder() override;

    // Recording or finishing the file.
    bool isActive() const;
    // Length recorded so far, in milliseconds.
    qint64 duration() const;

    Q_INVOKABLE void start();
    Q_INVOKABLE void finish();
    Q_INVOKABLE void cancel();

Q_SIGNALS:
    void activeChanged();
    void durationChanged();
    // The file of a finished recording; the caller sends it (and the core owns it from then on).
    void finished(const QString &path, qint64 durationMs);
    // finish() came before MinimumMs: nothing was kept.
    void tooShort();
    // Recording did not start or broke off; message is for the user.
    void failed(const QString &message);

private:
    enum class End { None, Keep, Discard };

    // Directory for new recordings (created when missing), or an empty string.
    QString directory() const;
    void onStateChanged();
    void fail(const QString &message);
    void reset();
    void feedTone();

    QMediaCaptureSession *m_session = nullptr;
    QMediaRecorder *m_recorder = nullptr;
    QAudioInput *m_input = nullptr;
    QAudioBufferInput *m_toneInput = nullptr;
    QTimer *m_toneTimer = nullptr;
    qint64 m_toneFrames = 0;
    QString m_path;
    qint64 m_duration = 0;
    End m_end = End::None;
    bool m_active = false;
};

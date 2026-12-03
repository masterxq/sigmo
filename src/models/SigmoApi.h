// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QColor>
#include <QDateTime>
#include <QHash>
#include <QImage>
#include <QJsonObject>
#include <QMap>
#include <QObject>
#include <QPointer>
#include <QSet>
#include <QUrl>
#include <QVariantMap>

#include "bridge/CoreBackend.h"
#include "platform/ContactDirectory.h"

Q_MOC_INCLUDE("CallSession.h")

class CallSession;
class QTimer;

// QML singleton "Sigmo" (module org.sigmo.models): the state of the app in one place and the commands of the core
// as invokables.
//
// State: start-up of the core (coreState), account and onboarding, connection and fetching (syncState), the first
// sync after linking (initialSync), counters, options.
// Commands: every invokable that talks to the core returns the command id (> 0). Its outcome arrives as
// commandFinished(id, ok, error, data); every failure also as commandFailed(id, cmd, error, text) with a readable
// text, unless the page took the id over with claim(id) and shows the error itself. No command fails silently: a
// core that does not answer in time yields error "timeout", a stopped core "core_stopped". busyCommands lists the
// commands in flight.
class SigmoApi : public QObject
{
    Q_OBJECT
    // Start-up of the core: "starting", "running", "keyFailed" (the wallet did not hand out the key; retryStart()),
    // "databaseFailed" (the data does not open with its key; requestDataReset()), "startFailed" (other error, e.g.
    // storage full; retryStart()). coreError is the reason as a translated sentence without error codes,
    // coreErrorDetail the technical rest of the core's message (without its class), "" when there is none.
    Q_PROPERTY(QString coreState READ coreState NOTIFY coreStateChanged)
    Q_PROPERTY(QString coreError READ coreError NOTIFY coreStateChanged)
    Q_PROPERTY(QString coreErrorDetail READ coreErrorDetail NOTIFY coreStateChanged)
    // Account
    Q_PROPERTY(QString accountState READ accountState NOTIFY accountChanged)
    // registered: the service accepts this device, it can send and receive. hasAccount: the data of an account is
    // here, also while the service no longer accepts the device (unlinked) and while it is set up again; its chats
    // can be read then, nothing can be sent.
    Q_PROPERTY(bool registered READ registered NOTIFY accountChanged)
    Q_PROPERTY(bool hasAccount READ hasAccount NOTIFY accountChanged)
    Q_PROPERTY(QString phoneNumber READ phoneNumber NOTIFY accountChanged)
    Q_PROPERTY(QString aci READ aci NOTIFY accountChanged)
    Q_PROPERTY(bool primaryDevice READ primaryDevice NOTIFY accountChanged)
    Q_PROPERTY(int deviceId READ deviceId NOTIFY accountChanged)
    // The account could not be loaded (core event error, scope "account"); "" if none.
    Q_PROPERTY(QString accountError READ accountError NOTIFY accountErrorChanged)
    // Onboarding
    Q_PROPERTY(QString provisioningUrl READ provisioningUrl NOTIFY provisioningUrlChanged)
    // Linking failed or ended without success; "" if none.
    Q_PROPERTY(QString linkError READ linkError NOTIFY linkErrorChanged)
    Q_PROPERTY(QString registrationStep READ registrationStep NOTIFY registrationChanged)
    Q_PROPERTY(QString registrationMessage READ registrationMessage NOTIFY registrationChanged)
    // All fields of the last registration event (retry_after, next_sms, next_call, next_verification_attempt,
    // time_remaining, transport, ...).
    Q_PROPERTY(QVariantMap registrationInfo READ registrationInfo NOTIFY registrationChanged)
    Q_PROPERTY(qint64 voiceAvailableAt READ voiceAvailableAt NOTIFY registrationChanged)
    Q_PROPERTY(QString captchaToken READ captchaToken WRITE setCaptchaToken NOTIFY captchaTokenChanged)
    Q_PROPERTY(QString captchaUrl READ captchaUrl CONSTANT)
    // Connection of the core and the scheduler around it
    Q_PROPERTY(QString connectionState READ connectionState NOTIFY connectionChanged)
    Q_PROPERTY(QString connectionError READ connectionError NOTIFY connectionChanged)
    // "offline", "connected", "idle", "fetching", "backoff", "suspending", "asleep"
    Q_PROPERTY(QString syncState READ syncState NOTIFY syncStatusChanged)
    // The queue of the server is being fetched.
    Q_PROPERTY(bool syncing READ syncing NOTIFY syncStatusChanged)
    // ms since epoch, 0 = none
    Q_PROPERTY(qint64 lastSync READ lastSync NOTIFY syncStatusChanged)
    Q_PROPERTY(qint64 nextSync READ nextSync NOTIFY syncStatusChanged)
    Q_PROPERTY(qint64 retryAt READ retryAt NOTIFY syncStatusChanged)
    // First sync after linking, per kind: {contacts: {state, count, error, at}, groups: {...}, blocked, config, queue,
    // history}; state "unknown" until the core reports.
    Q_PROPERTY(QVariantMap initialSync READ initialSync NOTIFY initialSyncChanged)
    // Commands in flight (names, once per running command).
    Q_PROPERTY(QStringList busyCommands READ busyCommands NOTIFY busyChanged)
    // Counters, profile, options
    Q_PROPERTY(int unreadTotal READ unreadTotal NOTIFY unreadTotalChanged)
    // Own profile {given_name, family_name, about, avatar, number, username} plus "name" (display name)
    Q_PROPERTY(QVariantMap profile READ profile NOTIFY profileChanged)
    // Settings object (UiSettings); null when not provided.
    Q_PROPERTY(QObject *settings READ settings NOTIFY settingsChanged)
    // Thread currently shown in the window ("" if none). Written by the UI; its messages raise no notifications.
    Q_PROPERTY(QString activeThread READ activeThread WRITE setActiveThread NOTIFY activeThreadChanged)
    // Whether the main window is visible and active. Written by the UI.
    Q_PROPERTY(bool windowActive READ windowActive WRITE setWindowActive NOTIFY windowActiveChanged)
    // Account options {read_receipts, typing_indicators, link_previews, auto_download_max_bytes, calls_relay,
    // calls_when_muted}.
    Q_PROPERTY(QVariantMap options READ options NOTIFY optionsChanged)
    // Token of an open captcha challenge for sending ("" if none); messages stay pending until it is solved.
    Q_PROPERTY(QString sendCaptchaToken READ sendCaptchaToken NOTIFY sendCaptchaChanged)
    Q_PROPERTY(QString sendCaptchaUrl READ sendCaptchaUrl CONSTANT)
    // File for the UI's own settings (QtCore Settings in Main.qml); empty means Qt's default location.
    Q_PROPERTY(QUrl uiSettingsLocation READ uiSettingsLocation NOTIFY uiSettingsLocationChanged)
    // A phone book is attached and enabled.
    Q_PROPERTY(bool phoneBookActive READ phoneBookActive NOTIFY phoneBookChanged)
    // The call of this process (CallSession).
    Q_PROPERTY(CallSession *call READ call CONSTANT)

public:
    // contacts: the program's contact directory (not owned).
    SigmoApi(CoreBackend *core, ContactDirectory *contacts, QObject *parent = nullptr);
    ~SigmoApi() override;

    static SigmoApi *instance();
    CoreBackend *core() const { return m_core; }
    ContactDirectory *contacts() const { return m_contacts; }
    CallSession *call() const { return m_call; }

    // Sends a command of the core (fields without "cmd") and tracks it like the invokables below: the id, then
    // commandFinished, and commandFailed unless claimed. For helpers of this API (CallSession).
    qint64 command(const QString &cmd, QJsonObject fields = {});

    QString coreState() const { return m_coreState; }
    QString coreError() const { return m_coreError; }
    QString coreErrorDetail() const { return m_coreErrorDetail; }
    // Set by the app from the start-up of the core. error is the start error as reported: a core error with its
    // class ("wrong_key: ...", see docs/schnittstelle.md) or a readable sentence (key errors).
    void setCoreState(const QString &state, const QString &error = {});

    QString accountState() const { return m_accountState; }
    bool registered() const { return m_accountState == QLatin1String("registered"); }
    bool hasAccount() const { return !m_aci.isEmpty() && m_accountState != QLatin1String("unregistered"); }
    QString phoneNumber() const { return m_number; }
    QString aci() const { return m_aci; }
    bool primaryDevice() const { return m_primary; }
    int deviceId() const { return m_deviceId; }
    QString accountError() const { return m_accountError; }
    QString provisioningUrl() const { return m_provisioningUrl; }
    QString linkError() const { return m_linkError; }
    QString registrationStep() const { return m_registrationStep; }
    QString registrationMessage() const { return m_registrationMessage; }
    QVariantMap registrationInfo() const { return m_registrationInfo; }
    qint64 voiceAvailableAt() const { return m_voiceAvailableAt; }
    QString captchaToken() const { return m_captchaToken; }
    void setCaptchaToken(const QString &token);
    QString captchaUrl() const;
    QString connectionState() const { return m_connectionState; }
    QString connectionError() const { return m_connectionError; }
    QString syncState() const { return m_syncState; }
    bool syncing() const { return m_syncing; }
    qint64 lastSync() const { return m_lastSync; }
    qint64 nextSync() const { return m_nextSync; }
    qint64 retryAt() const { return m_retryAt; }
    // Set by the app from the scheduler.
    void setSyncStatus(const QString &state, bool syncing, qint64 lastSync, qint64 nextSync, qint64 retryAt);
    QVariantMap initialSync() const { return m_initialSync; }
    QStringList busyCommands() const;
    int unreadTotal() const { return m_unreadTotal; }
    QVariantMap profile() const { return m_profile; }
    QObject *settings() const { return m_settings; }
    void setSettings(QObject *settings);
    QString activeThread() const { return m_activeThread; }
    void setActiveThread(const QString &thread);
    bool windowActive() const { return m_windowActive; }
    void setWindowActive(bool active);
    QVariantMap options() const { return m_options; }
    QString sendCaptchaToken() const { return m_sendCaptchaToken; }
    QString sendCaptchaUrl() const;
    QUrl uiSettingsLocation() const { return m_uiSettingsLocation; }
    void setUiSettingsLocation(const QUrl &location);
    bool phoneBookActive() const;

    // Command results
    // The page shows the outcome of this command itself: no commandFailed for it.
    Q_INVOKABLE void claim(qint64 id);
    Q_INVOKABLE bool isBusy(const QString &cmd) const;
    // Readable text for a failed command ("Sending failed: no connection").
    Q_INVOKABLE QString errorText(const QString &cmd, const QString &error) const;

    // Start-up
    // After keyFailed or startFailed: read the key and start the core again.
    Q_INVOKABLE void retryStart();
    // After databaseFailed: keep the old data aside and start with empty data.
    Q_INVOKABLE void requestDataReset();

    // Account and onboarding
    Q_INVOKABLE qint64 linkSecondary(const QString &deviceName);
    Q_INVOKABLE qint64 cancelLinking();
    Q_INVOKABLE qint64 registerPrimary(const QString &phone, const QString &captcha, const QString &transport);
    Q_INVOKABLE qint64 confirmCode(const QString &code);
    Q_INVOKABLE qint64 logout();
    Q_INVOKABLE qint64 requestDevices();
    Q_INVOKABLE qint64 unlinkDevice(int deviceId);
    Q_INVOKABLE void resetRegistration();
    // what: contacts, groups, blocked, config
    Q_INVOKABLE qint64 requestSync(const QString &what);
    // Fetch messages now (scheduler).
    Q_INVOKABLE void fetchNow();

    // Messages
    // mentions: [{start, length, aci}] of the "@Name" texts in body (UTF-16 offsets, as QString/JS indexes).
    Q_INVOKABLE qint64 sendMessage(const QString &thread, const QString &body, const QVariantMap &quote = {},
                                   const QStringList &attachments = {}, const QVariantList &mentions = {});
    // A message sent later, at `at` (ms since epoch); kept on this device only (scheduledMessages()).
    Q_INVOKABLE qint64 scheduleMessage(const QString &thread, qint64 at, const QString &body, const QVariantMap &quote = {},
                                       const QStringList &attachments = {}, const QVariantList &mentions = {});
    // Another text and (at > 0) time for a scheduled message.
    Q_INVOKABLE qint64 updateScheduled(qint64 id, qint64 at, const QString &body, const QVariantList &mentions = {});
    Q_INVOKABLE qint64 deleteScheduled(qint64 id);
    Q_INVOKABLE qint64 sendScheduledNow(qint64 id);
    // [{id, thread, at, body, mentions, quote, attachments: [{path, name, mime, voice_note}]}], earliest first.
    Q_INVOKABLE QVariantList scheduledMessages(const QString &thread) const;
    // A recorded voice message (VoiceRecorder): the file as the message's only attachment, marked as voice message.
    Q_INVOKABLE qint64 sendVoiceNote(const QString &thread, const QString &path, const QVariantMap &quote = {});
    // A sticker of an installed pack (stickerPacks()).
    Q_INVOKABLE qint64 sendSticker(const QString &thread, const QString &packId, int stickerId, const QVariantMap &quote = {});
    // Installed sticker packs; the result data holds {packs: [{id, title, author, cover, stickers: [{id, emoji, file}]}]}.
    Q_INVOKABLE qint64 requestStickerPacks();
    // Installs the pack of a received sticker (attachment `index` of message `messageId`).
    Q_INVOKABLE qint64 installStickerPack(qint64 messageId, int index);
    Q_INVOKABLE qint64 createPoll(const QString &thread, const QString &question, const QStringList &options, bool multiple);
    // Our choice in a poll (option indexes; empty withdraws the vote).
    Q_INVOKABLE qint64 votePoll(const QString &thread, const QString &targetAuthor, qint64 targetTs, const QVariantList &options);
    Q_INVOKABLE qint64 endPoll(const QString &thread, qint64 targetTs);
    // View-once media was looked at: it goes away here and on the other devices.
    Q_INVOKABLE qint64 openViewOnce(qint64 messageId);
    Q_INVOKABLE qint64 react(const QString &thread, const QString &targetAuthor, qint64 targetTs, const QString &emoji,
                             bool remove = false);
    Q_INVOKABLE qint64 editMessage(const QString &thread, qint64 targetTs, const QString &body, const QVariantList &mentions = {});
    Q_INVOKABLE qint64 deleteMessage(const QString &thread, const QString &targetAuthor, qint64 targetTs,
                                     bool forEveryone);
    Q_INVOKABLE qint64 markRead(const QString &thread, qint64 upToTs);
    Q_INVOKABLE qint64 sendTyping(const QString &thread, bool started);
    Q_INVOKABLE qint64 setDraft(const QString &thread, const QString &text);
    Q_INVOKABLE qint64 downloadAttachment(qint64 messageId, int index);

    // Threads
    Q_INVOKABLE qint64 deleteThread(const QString &thread);
    Q_INVOKABLE qint64 archiveThread(const QString &thread, bool archived);
    // until: 0 = unmute, -1 = always, otherwise ms since epoch
    Q_INVOKABLE qint64 muteThread(const QString &thread, qint64 until);
    Q_INVOKABLE qint64 setBlocked(const QString &thread, bool blocked);
    // Disappearing messages: seconds, 0 = off (command thread_set_expiry).
    Q_INVOKABLE qint64 setExpiry(const QString &thread, int seconds);

    // Groups
    Q_INVOKABLE qint64 createGroup(const QString &title, const QStringList &members, const QString &avatar = {});
    // changes: any of title, description, avatar ("" removes the avatar)
    Q_INVOKABLE qint64 updateGroup(const QString &group, const QVariantMap &changes);
    Q_INVOKABLE qint64 addGroupMembers(const QString &group, const QStringList &members);
    Q_INVOKABLE qint64 removeGroupMember(const QString &group, const QString &member);
    // newAdmin: ACI of the member who becomes admin when the last admin leaves.
    Q_INVOKABLE qint64 leaveGroup(const QString &group, const QString &newAdmin = {});
    // Lets someone in who asked to join through the invite link, or turns them down.
    Q_INVOKABLE qint64 answerJoinRequest(const QString &group, const QString &member, bool approve);
    // Invite links: what the group shows to link holders (result data of group_link_info), joining or asking to
    // join, withdrawing the request.
    Q_INVOKABLE qint64 groupLinkInfo(const QString &link);
    Q_INVOKABLE qint64 joinGroup(const QString &link);
    Q_INVOKABLE qint64 cancelJoinRequest(const QString &group);
    // Whether text is a group invite link (https://signal.group/#… or sgnl://signal.group/#…).
    Q_INVOKABLE bool isGroupLink(const QString &text) const;
    // A link tapped in a message: group invite links open in Sigmo, everything else in its application.
    Q_INVOKABLE void openLink(const QString &url);
    // The invite link waiting for the window (set by handleGroupLink), emptied by taking it.
    Q_INVOKABLE QString takeGroupLink();

    // Profile and contacts
    // changes: any of given_name, family_name, about, avatar ("" removes the avatar)
    Q_INVOKABLE qint64 setProfile(const QVariantMap &changes);
    // phone number (any format, completed with the default calling code) or username; result data {aci, name}
    Q_INVOKABLE qint64 lookupContact(const QString &phoneOrUsername);
    Q_INVOKABLE qint64 setVerified(const QString &aci, bool verified);
    // changes: any of read_receipts, typing_indicators, link_previews, calls_relay, calls_when_muted (bool),
    // auto_download_max_bytes (number)
    Q_INVOKABLE qint64 setOptions(const QVariantMap &changes);
    // Solves the open send challenge with a "signalcaptcha://…" link or a bare token.
    Q_INVOKABLE qint64 submitCaptcha(const QString &captcha);

    // Queries
    // Thread object with title and avatar resolved (see ContactDirectory) and "muted" (bool, now).
    Q_INVOKABLE QVariantMap thread(const QString &thread) const;
    Q_INVOKABLE QVariantMap group(const QString &group) const;
    Q_INVOKABLE QVariantMap identity(const QString &aci) const;
    // {aci, name, number, username, avatar, about, about_emoji, blocked} as the core has it; empty when unknown.
    Q_INVOKABLE QVariantMap contact(const QString &aci) const;
    // {db_bytes, attachments_bytes, avatars_bytes}
    Q_INVOKABLE QVariantMap storageUsage() const;
    Q_INVOKABLE QString threadForContact(const QString &aci) const;
    Q_INVOKABLE QString aciOfThread(const QString &thread) const;
    // "You" for the own ACI, else contactName().
    Q_INVOKABLE QString displayName(const QString &aci) const;
    // Phone book name, then the core's name (unless only an ACI), number, user name, "Unknown".
    Q_INVOKABLE QString contactName(const QString &aci, const QString &coreName = {}) const;
    // Signal picture first, phone book photo as fallback; a local path or an image:// URL; empty for none.
    Q_INVOKABLE QString contactAvatar(const QString &aci, const QString &coreAvatar = {}) const;
    Q_INVOKABLE QString phoneBookName(const QString &e164) const;
    // "image://sigmo-phonebook/<e164>/<generation>" if the phone book has a photo for the number, else "".
    Q_INVOKABLE QString phoneBookPhoto(const QString &e164) const;
    // Thread object with title, avatar and "muted" resolved.
    QVariantMap resolveThread(QVariantMap thread) const;
    static bool isMuted(const QVariantMap &thread);
    // Turns a MIME type the core sends instead of text (last_snippet, notify.body) into a readable label; with the
    // kind and mentions of the message (last_kind, last_mentions) also polls, stickers, stories ... and names.
    Q_INVOKABLE QString formatSnippet(const QString &snippet, const QString &kind = {}, const QVariantList &mentions = {}) const;
    // A message text with "@Name" for its mentions: {text, mentions, styles} (see MessageText::displayText).
    Q_INVOKABLE QVariantMap displayText(const QString &body, const QVariantList &mentions, const QVariantList &styles = {}) const;
    // The name a mention shows: the own profile name for ourselves, else contactName().
    Q_INVOKABLE QString mentionName(const QString &aci) const;
    Q_INVOKABLE QStringList typingNames(const QString &thread) const;

    // Helpers
    Q_INVOKABLE QColor avatarColor(const QString &key) const;
    Q_INVOKABLE QString formatListTime(qint64 ms) const;
    Q_INVOKABLE QString formatTime(qint64 ms) const;
    Q_INVOKABLE QString formatDay(qint64 ms) const;
    Q_INVOKABLE QString formatDateTime(qint64 ms) const;
    Q_INVOKABLE QString formatSize(qint64 bytes) const;
    Q_INVOKABLE QString formatMuteUntil(qint64 until) const;
    // "1 week", "8 hours", ...; "Off" for 0.
    Q_INVOKABLE QString formatExpiry(int seconds) const;
    // Choices for the timer [{seconds, text}], as in Signal.
    Q_INVOKABLE QVariantList expiryChoices() const;
    Q_INVOKABLE QString formatPhone(const QString &e164) const;
    // [{name, code ("+49"), iso ("DE")}], sorted by name; the entry for the system locale comes first.
    Q_INVOKABLE QVariantList countryCodes() const;
    // Calling code for numbers typed without one: setting, else the own number's, else the locale's.
    Q_INVOKABLE QString defaultCountryCode() const;
    // E.164 from a number typed in any format; "" when it is not a plausible number.
    Q_INVOKABLE QString toE164(const QString &countryCode, const QString &number) const;
    Q_INVOKABLE QString localPath(const QUrl &url) const;
    Q_INVOKABLE QUrl fileUrl(const QString &path) const;
    Q_INVOKABLE void copyToClipboard(const QString &text) const;
    Q_INVOKABLE qint64 now() const { return QDateTime::currentMSecsSinceEpoch(); }
    // Diagnostics: true if the part `name` is turned off with SIGMO_PERF_OFF (see PerfDiagnostics.h).
    Q_INVOKABLE bool perfOff(const QString &name) const;

public Q_SLOTS:
    // Asks the UI to show this thread (e.g. from a notification).
    void openThread(const QString &thread);
    // Opens the thread (if needed) and puts the cursor into its message field, e.g. for "Reply" in a notification.
    void focusComposer(const QString &thread);
    // Accepts "signalcaptcha://<token>" (from a URL handler) or a bare token. With an open send challenge on a
    // registered account it is submitted there (submit_captcha), otherwise it fills the registration captcha.
    void handleCaptchaUrl(const QString &url);
    // A group invite link from outside (browser, other apps) or from a message: kept for the window, which shows
    // the group and offers to join (groupLinkRequested).
    void handleGroupLink(const QString &url);
    // Reloads account state, profile, options, counters and the sync state from the core.
    void refresh();

Q_SIGNALS:
    void coreStateChanged();
    void accountChanged();
    void accountErrorChanged();
    void provisioningUrlChanged();
    void linkErrorChanged();
    void registrationChanged();
    void captchaTokenChanged();
    void connectionChanged();
    void syncStatusChanged();
    void initialSyncChanged();
    void busyChanged();
    void unreadTotalChanged();
    void profileChanged();
    void settingsChanged();
    void activeThreadChanged();
    void windowActiveChanged();
    void optionsChanged();
    void sendCaptchaChanged();
    void uiSettingsLocationChanged();
    void contactsChanged();
    // Phone book attached, enabled/disabled or its contents changed: names and pictures may differ.
    void phoneBookChanged();
    // Requests to the app.
    void retryStartRequested();
    void dataResetRequested();
    void fetchRequested();
    // A send challenge was solved (ok) or rejected (error); the dialog closes or shows the error.
    void captchaSubmitted(bool ok, const QString &error);

    void commandFinished(qint64 id, bool ok, const QString &error, const QVariantMap &data);
    void commandFailed(qint64 id, const QString &cmd, const QString &error, const QString &text);
    void openThreadRequested(const QString &thread);
    // A group invite link waits (takeGroupLink).
    void groupLinkRequested();
    void composerFocusRequested(const QString &thread);
    // Core event "error" (scope "account", "send", ...).
    void errorOccurred(const QString &scope, const QString &message);
    void identityChanged(const QString &aci);
    void typingChanged(const QString &thread);
    // The scheduled messages of the thread changed (scheduledMessages()).
    void scheduledChanged(const QString &thread);

    // Raw core events for the models.
    void coreEvent(const QString &type, const QJsonObject &payload);

private:
    QJsonValue ask(const QString &q, QJsonObject fields = {}) const;
    void onEvent(const QString &type, const QJsonObject &payload);
    void onResult(const QJsonObject &result);
    void applyAccount(const QJsonObject &o);
    void applyProfile(const QJsonObject &o);
    void applySyncEntry(const QString &what, const QVariantMap &entry);
    void setProvisioningUrl(const QString &url);
    void setLinkError(const QString &error);
    void expireTyping();
    void watchMute(const QJsonObject &thread);
    void onMuteTimer();

    QPointer<CoreBackend> m_core;
    QPointer<ContactDirectory> m_contacts;
    CallSession *m_call = nullptr;
    QPointer<QObject> m_settings;
    // The app reports "starting" while it brings the core up; a backend given ready (demo session, tests) runs.
    QString m_coreState = QStringLiteral("running");
    QString m_coreError;
    QString m_coreErrorDetail;
    QString m_accountState = QStringLiteral("unregistered");
    QString m_number;
    QString m_aci;
    bool m_primary = false;
    int m_deviceId = 0;
    QString m_accountError;
    QString m_provisioningUrl;
    QString m_linkError;
    QString m_registrationStep;
    QString m_registrationMessage;
    QVariantMap m_registrationInfo;
    qint64 m_voiceAvailableAt = 0;
    QString m_captchaToken;
    QString m_connectionState = QStringLiteral("offline");
    QString m_connectionError;
    QString m_syncState = QStringLiteral("idle");
    bool m_syncing = false;
    qint64 m_lastSync = 0;
    qint64 m_nextSync = 0;
    qint64 m_retryAt = 0;
    QVariantMap m_initialSync;
    int m_unreadTotal = 0;
    QVariantMap m_profile;
    QVariantMap m_options;
    QString m_sendCaptchaToken;
    QString m_groupLink;
    qint64 m_captchaCommand = -1;
    QUrl m_uiSettingsLocation;
    QString m_activeThread;
    bool m_windowActive = false;
    // Commands sent from here, and those whose failure the page shows itself.
    QHash<qint64, QString> m_own;
    QSet<qint64> m_claimed;
    // A registration event arrived since the last register_primary/confirm_code was sent.
    bool m_registrationAnswered = false;
    // thread -> author -> expiry
    QHash<QString, QHash<QString, QDateTime>> m_typing;
    QTimer *m_typingTimer = nullptr;
    // End of temporary mutes: ms -> threads
    QMap<qint64, QSet<QString>> m_muteEnds;
    QTimer *m_muteTimer = nullptr;
};

// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include <QColor>
#include <QDateTime>
#include <QHash>
#include <QImage>
#include <QJsonObject>
#include <QObject>
#include <QPointer>
#include <QUrl>
#include <QVariantMap>

#include "bridge/CoreBackend.h"
class QTimer;

// QML singleton "Sigmo" (module org.sigmo.models): account, connection and unread state, commands of the core
// as invokables, and small formatting helpers for the pages. Commands return the command id; the outcome
// arrives as commandFinished(id, ok, error, data).
class SigmoApi : public QObject
{
    Q_OBJECT
    // Account
    Q_PROPERTY(QString accountState READ accountState NOTIFY accountChanged)
    Q_PROPERTY(bool registered READ registered NOTIFY accountChanged)
    Q_PROPERTY(QString phoneNumber READ phoneNumber NOTIFY accountChanged)
    Q_PROPERTY(QString aci READ aci NOTIFY accountChanged)
    Q_PROPERTY(bool primaryDevice READ primaryDevice NOTIFY accountChanged)
    Q_PROPERTY(int deviceId READ deviceId NOTIFY accountChanged)
    // Onboarding
    Q_PROPERTY(QString provisioningUrl READ provisioningUrl NOTIFY provisioningUrlChanged)
    Q_PROPERTY(QString registrationStep READ registrationStep NOTIFY registrationChanged)
    Q_PROPERTY(QString registrationMessage READ registrationMessage NOTIFY registrationChanged)
    Q_PROPERTY(qint64 voiceAvailableAt READ voiceAvailableAt NOTIFY registrationChanged)
    Q_PROPERTY(QString captchaToken READ captchaToken WRITE setCaptchaToken NOTIFY captchaTokenChanged)
    Q_PROPERTY(QString captchaUrl READ captchaUrl CONSTANT)
    // Connection and counters
    Q_PROPERTY(QString connectionState READ connectionState NOTIFY connectionChanged)
    Q_PROPERTY(QString connectionError READ connectionError NOTIFY connectionChanged)
    Q_PROPERTY(int unreadTotal READ unreadTotal NOTIFY unreadTotalChanged)
    // Own profile {given_name, family_name, about, avatar, number, username} plus "name" (display name)
    Q_PROPERTY(QVariantMap profile READ profile NOTIFY profileChanged)
    // Platform settings object (owned by the platform track); null when not provided.
    Q_PROPERTY(QObject *settings READ settings NOTIFY settingsChanged)
    // Thread currently shown in the window ("" if none). Written by the UI, read by the platform side to
    // suppress notifications for the visible chat.
    Q_PROPERTY(QString activeThread READ activeThread WRITE setActiveThread NOTIFY activeThreadChanged)
    // Whether the main window is visible and active. Written by the app.
    Q_PROPERTY(bool windowActive READ windowActive WRITE setWindowActive NOTIFY windowActiveChanged)
    // Account options {read_receipts, typing_indicators, link_previews} (query "options", event "options").
    Q_PROPERTY(QVariantMap options READ options NOTIFY optionsChanged)
    // Token of an open captcha challenge for sending ("" if none); messages stay pending until it is solved.
    Q_PROPERTY(QString sendCaptchaToken READ sendCaptchaToken NOTIFY sendCaptchaChanged)
    Q_PROPERTY(QString sendCaptchaUrl READ sendCaptchaUrl CONSTANT)
    // Last error opening the databases (errorOccurred with scope "database"); "" if none. Kept so a window
    // opened later can still offer to start over.
    Q_PROPERTY(QString databaseError READ databaseError NOTIFY databaseErrorChanged)
    // Last error reading the database key from the wallet (errorOccurred with scope "keychain"); "" if none. The
    // data is intact; retryKey() asks the wallet again.
    Q_PROPERTY(QString keyError READ keyError NOTIFY keyErrorChanged)
    // File for the UI's own settings (QtCore Settings in Main.qml); empty means Qt's default location.
    Q_PROPERTY(QUrl uiSettingsLocation READ uiSettingsLocation NOTIFY uiSettingsLocationChanged)
    // A phone book is attached and enabled (it has entries or is still loading).
    Q_PROPERTY(bool phoneBookActive READ phoneBookActive NOTIFY phoneBookChanged)

public:
    explicit SigmoApi(CoreBackend *core, QObject *parent = nullptr);
    ~SigmoApi() override;

    static SigmoApi *instance();
    CoreBackend *core() const { return m_core; }

    QString accountState() const { return m_accountState; }
    bool registered() const { return m_accountState == QLatin1String("registered"); }
    QString phoneNumber() const { return m_number; }
    QString aci() const { return m_aci; }
    bool primaryDevice() const { return m_primary; }
    int deviceId() const { return m_deviceId; }
    QString provisioningUrl() const { return m_provisioningUrl; }
    QString registrationStep() const { return m_registrationStep; }
    QString registrationMessage() const { return m_registrationMessage; }
    qint64 voiceAvailableAt() const { return m_voiceAvailableAt; }
    QString captchaToken() const { return m_captchaToken; }
    void setCaptchaToken(const QString &token);
    QString captchaUrl() const;
    QString connectionState() const { return m_connectionState; }
    QString connectionError() const { return m_connectionError; }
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
    QString databaseError() const { return m_databaseError; }
    QString keyError() const { return m_keyError; }
    QUrl uiSettingsLocation() const { return m_uiSettingsLocation; }
    void setUiSettingsLocation(const QUrl &location);

    // Phone book (platform AddressBook, used through its invokables nameFor/hasPhoto/photoImage/entryList, its
    // "enabled" property and its changed() signal). Ownership stays with the caller.
    void setAddressBook(QObject *book);
    QObject *addressBook() const { return m_addressBook; }
    bool phoneBookActive() const;
    // [{name, number, uri}] sorted by name; empty when no phone book is active.
    QVariantList phoneBookEntries() const;
    QImage phoneBookImage(const QString &e164) const;

    // Account and onboarding
    Q_INVOKABLE qint64 linkSecondary(const QString &deviceName);
    Q_INVOKABLE qint64 registerPrimary(const QString &phone, const QString &captcha, const QString &transport);
    Q_INVOKABLE qint64 confirmCode(const QString &code, const QString &pin = QString());
    Q_INVOKABLE qint64 setPin(const QString &pin);
    Q_INVOKABLE qint64 logout();
    Q_INVOKABLE qint64 requestDevices();
    Q_INVOKABLE qint64 unlinkDevice(int deviceId);
    Q_INVOKABLE void resetRegistration();

    // Messages
    Q_INVOKABLE qint64 sendMessage(const QString &thread, const QString &body, const QVariantMap &quote = {},
                                   const QStringList &attachments = {});
    Q_INVOKABLE qint64 react(const QString &thread, const QString &targetAuthor, qint64 targetTs, const QString &emoji,
                             bool remove = false);
    Q_INVOKABLE qint64 editMessage(const QString &thread, qint64 targetTs, const QString &body);
    Q_INVOKABLE qint64 deleteMessage(const QString &thread, const QString &targetAuthor, qint64 targetTs,
                                     bool forEveryone);
    Q_INVOKABLE qint64 markRead(const QString &thread, qint64 upToTs);
    Q_INVOKABLE void sendTyping(const QString &thread, bool started);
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
    // Current timer of a thread in seconds: thread.expire_timer if the core sends it, otherwise derived from the
    // newest messages (last expire_timer system message, or expires_in of the newest message).
    Q_INVOKABLE int expireTimer(const QString &thread) const;

    // Groups
    Q_INVOKABLE qint64 createGroup(const QString &title, const QStringList &members, const QString &avatar = {});
    // changes: any of title, description, avatar ("" removes the avatar)
    Q_INVOKABLE qint64 updateGroup(const QString &group, const QVariantMap &changes);
    Q_INVOKABLE qint64 addGroupMembers(const QString &group, const QStringList &members);
    Q_INVOKABLE qint64 removeGroupMember(const QString &group, const QString &member);
    Q_INVOKABLE qint64 leaveGroup(const QString &group);

    // Profile and contacts
    // changes: any of given_name, family_name, about, avatar ("" removes the avatar)
    Q_INVOKABLE qint64 setProfile(const QVariantMap &changes);
    // phone number (E.164, digits) or username; the result data carries {aci, name}
    Q_INVOKABLE qint64 lookupContact(const QString &phoneOrUsername);
    Q_INVOKABLE qint64 setVerified(const QString &aci, bool verified);
    // changes: any of read_receipts, typing_indicators, link_previews (bool)
    Q_INVOKABLE qint64 setOptions(const QVariantMap &changes);
    // Solves the open send challenge with a "signalcaptcha://…" link or a bare token.
    Q_INVOKABLE qint64 submitCaptcha(const QString &captcha);
    // Start over after a database error: emits dataResetRequested() (the app keeps the old data aside and
    // restarts the core) and clears databaseError.
    Q_INVOKABLE void requestDataReset();
    // Try reading the database key again after a wallet error: emits keyRetryRequested() and clears keyError.
    Q_INVOKABLE void retryKey();

    // Queries
    Q_INVOKABLE QVariantMap thread(const QString &thread) const;
    Q_INVOKABLE QVariantMap group(const QString &group) const;
    Q_INVOKABLE QVariantMap identity(const QString &aci) const;
    Q_INVOKABLE QVariantMap contact(const QString &aci) const;
    Q_INVOKABLE QString threadForContact(const QString &aci) const;
    Q_INVOKABLE QString aciOfThread(const QString &thread) const;
    Q_INVOKABLE QString displayName(const QString &aci) const;
    // Name for a contact: phone book name, then the core's name (unless it is only the ACI), then the phone
    // number, then "Unknown". coreName is what the core delivered (thread title, author_name, ...).
    Q_INVOKABLE QString contactName(const QString &aci, const QString &coreName = {}) const;
    // Picture for a contact: the Signal profile picture (coreAvatar) first, the phone book photo as fallback.
    // Returns a local path or an image:// URL; empty for none.
    Q_INVOKABLE QString contactAvatar(const QString &aci, const QString &coreAvatar = {}) const;
    Q_INVOKABLE QString phoneBookName(const QString &e164) const;
    // "image://sigmo-phonebook/<e164>/<generation>" if the phone book has a photo for the number, else "".
    Q_INVOKABLE QString phoneBookPhoto(const QString &e164) const;
    // Thread object with title and avatar resolved as above (contacts only; groups unchanged).
    QVariantMap resolveThread(QVariantMap thread) const;
    // Turns a MIME type the core sends instead of text (last_snippet, notify.body) into a readable label
    // ("📷 Photo"); other text is returned unchanged.
    Q_INVOKABLE QString formatSnippet(const QString &snippet) const;
    static bool looksLikeUuid(const QString &s);
    static bool looksLikeMimeType(const QString &s);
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
    Q_INVOKABLE QString defaultCountryCode() const;
    // Joins country code and national number into E.164 (strips spaces, leading zero of the national part).
    Q_INVOKABLE QString toE164(const QString &countryCode, const QString &number) const;
    Q_INVOKABLE QString localPath(const QUrl &url) const;
    Q_INVOKABLE QUrl fileUrl(const QString &path) const;
    Q_INVOKABLE void copyToClipboard(const QString &text) const;
    Q_INVOKABLE qint64 now() const { return QDateTime::currentMSecsSinceEpoch(); }

public Q_SLOTS:
    // Asks the UI to show this thread (e.g. from a notification).
    void openThread(const QString &thread);
    // Opens the thread (if needed) and puts the cursor into its message field, e.g. for "Reply" in a
    // notification.
    void focusComposer(const QString &thread);
    // Accepts "signalcaptcha://<token>" (from a URL handler) or a bare token. With an open send challenge on a
    // registered account it is submitted there (submit_captcha), otherwise it fills the registration captcha.
    void handleCaptchaUrl(const QString &url);
    // Reloads account state and profile from the core.
    void refresh();

Q_SIGNALS:
    void accountChanged();
    void provisioningUrlChanged();
    void registrationChanged();
    void captchaTokenChanged();
    void connectionChanged();
    void unreadTotalChanged();
    void profileChanged();
    void settingsChanged();
    void activeThreadChanged();
    void windowActiveChanged();
    void optionsChanged();
    void sendCaptchaChanged();
    void databaseErrorChanged();
    void uiSettingsLocationChanged();
    // The user asked to start over after a database error.
    void dataResetRequested();
    void keyErrorChanged();
    // The user asked to read the database key again.
    void keyRetryRequested();
    // A send challenge was solved (ok) or rejected (error); the dialog closes or shows the error.
    void captchaSubmitted(bool ok, const QString &error);

    void commandFinished(qint64 id, bool ok, const QString &error, const QVariantMap &data);
    void openThreadRequested(const QString &thread);
    void composerFocusRequested(const QString &thread);
    void callIncoming(const QString &thread, bool video);
    void errorOccurred(const QString &scope, const QString &message);
    void identityChanged(const QString &aci);
    void typingChanged(const QString &thread);
    void contactsChanged();
    // Phone book attached, enabled/disabled or its contents changed: names and pictures may differ.
    void phoneBookChanged();

    // Raw core events for the models.
    void coreEvent(const QString &type, const QJsonObject &payload);

private Q_SLOTS:
    void onPhoneBookChanged();

private:
    qint64 run(const QString &cmd, QJsonObject fields = {});
    QJsonValue ask(const QString &q, QJsonObject fields = {}) const;
    void onEvent(const QString &type, const QJsonObject &payload);
    void applyAccount(const QJsonObject &o);
    void applyProfile(const QJsonObject &o);
    void loadContacts();
    void expireTyping();

    QPointer<CoreBackend> m_core;
    QPointer<QObject> m_settings;
    QPointer<QObject> m_addressBook;
    int m_phoneBookGeneration = 0;
    QString m_accountState = QStringLiteral("unregistered");
    QString m_number;
    QString m_aci;
    bool m_primary = false;
    int m_deviceId = 0;
    QString m_provisioningUrl;
    QString m_registrationStep;
    QString m_registrationMessage;
    qint64 m_voiceAvailableAt = 0;
    QString m_captchaToken;
    QString m_connectionState = QStringLiteral("offline");
    QString m_connectionError;
    int m_unreadTotal = 0;
    QVariantMap m_profile;
    QVariantMap m_options;
    QString m_sendCaptchaToken;
    qint64 m_captchaCommand = -1;
    QString m_databaseError;
    QString m_keyError;
    QUrl m_uiSettingsLocation;
    QString m_activeThread;
    bool m_windowActive = false;
    QHash<QString, QVariantMap> m_contacts;
    // thread -> author -> expiry
    QHash<QString, QHash<QString, QDateTime>> m_typing;
    QTimer *m_typingTimer = nullptr;
};

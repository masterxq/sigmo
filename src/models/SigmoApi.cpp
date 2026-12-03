// SPDX-License-Identifier: AGPL-3.0-or-later
#include "SigmoApi.h"

#include "bridge/CoreBackend.h"
#include "CallSession.h"
#include "PerfDiagnostics.h"
#include "log/LogCategories.h"
#include "platform/ContactDirectory.h"
#include "platform/MessageText.h"
#include "platform/PhoneNumbers.h"

#include <KLocalizedString>

#include <QClipboard>
#include <QDesktopServices>
#include <QGuiApplication>
#include <QJsonArray>
#include <QLocale>
#include <QRegularExpression>
#include <QTimer>
#include <QUrl>
#include <QUuid>

#include <utility>

namespace
{
SigmoApi *s_instance = nullptr;
constexpr int TypingTimeoutMs = 15000;
const QStringList SyncKinds{QStringLiteral("contacts"), QStringLiteral("groups"), QStringLiteral("blocked"),
                            QStringLiteral("config"), QStringLiteral("queue")};

QJsonArray toArray(const QStringList &list)
{
    QJsonArray a;
    for (const auto &s : list)
        a.append(s);
    return a;
}

// The quoted message ({author, ts} from QML) of a message to send, when there is one.
void insertQuote(QJsonObject &f, const QVariantMap &quote)
{
    if (!quote.isEmpty())
        f.insert(QStringLiteral("quote"), QJsonObject{{QStringLiteral("author"), quote.value(QStringLiteral("author")).toString()},
                                                      {QStringLiteral("ts"), quote.value(QStringLiteral("ts")).toLongLong()}});
}

// Commands whose failures their pages show as part of their own state.
bool showsOwnErrors(const QString &cmd)
{
    return cmd == QLatin1String("register_primary") || cmd == QLatin1String("confirm_code")
        || cmd == QLatin1String("link_secondary") || cmd == QLatin1String("submit_captcha")
        || cmd == QLatin1String("typing") || cmd == QLatin1String("set_draft")
        // The call ended meanwhile (answered elsewhere, the caller gave up, hung up): the call page says how it ended,
        // and the buttons show the call's state.
        || cmd == QLatin1String("call_accept") || cmd == QLatin1String("call_decline") || cmd == QLatin1String("call_hangup")
        || cmd == QLatin1String("call_set");
}
}

SigmoApi::SigmoApi(CoreBackend *core, ContactDirectory *contacts, QObject *parent)
    : QObject(parent)
    , m_core(core)
    , m_contacts(contacts)
{
    s_instance = this;
    m_typingTimer = new QTimer(this);
    m_typingTimer->setInterval(1000);
    connect(m_typingTimer, &QTimer::timeout, this, &SigmoApi::expireTyping);
    m_muteTimer = new QTimer(this);
    m_muteTimer->setSingleShot(true);
    connect(m_muteTimer, &QTimer::timeout, this, &SigmoApi::onMuteTimer);
    for (const QString &what : SyncKinds)
        m_initialSync.insert(what, QVariantMap{{QStringLiteral("state"), QStringLiteral("unknown")}});
    m_initialSync.insert(QStringLiteral("history"), QStringLiteral("unsupported"));
    if (m_core) {
        connect(m_core, &CoreBackend::event, this, &SigmoApi::onEvent);
        connect(m_core, &CoreBackend::busyCommandsChanged, this, &SigmoApi::busyChanged);
    }
    // One signal for the models (contactsChanged); phoneBookChanged notifies the property only.
    connect(m_contacts, &ContactDirectory::changed, this, &SigmoApi::contactsChanged);
    connect(m_contacts, &ContactDirectory::changed, this, &SigmoApi::phoneBookChanged);
    m_call = new CallSession(this);
    refresh();
}

SigmoApi::~SigmoApi()
{
    if (s_instance == this)
        s_instance = nullptr;
}

SigmoApi *SigmoApi::instance()
{
    return s_instance;
}

void SigmoApi::setCoreState(const QString &state, const QString &error)
{
    // Start errors of the core begin with their class; the user gets a sentence for it, the rest as detail.
    static const QRegularExpression classed(QStringLiteral("^(wrong_key|db_corrupt|storage_full|io|core_running)(?::\\s*(.*))?$"),
                                            QRegularExpression::DotMatchesEverythingOption);
    QString text = error;
    QString detail;
    if (const auto m = classed.match(error); m.hasMatch()) {
        const QString kind = m.captured(1);
        detail = m.captured(2).trimmed();
        if (kind == QLatin1String("wrong_key"))
            text = i18n("Your messages do not open with their key. The key may be wrong, or the data damaged.");
        else if (kind == QLatin1String("db_corrupt"))
            text = i18n("The data of your messages is damaged.");
        else if (kind == QLatin1String("storage_full"))
            text = i18n("The storage of this device is full. Free some space and try again.");
        else if (kind == QLatin1String("io"))
            text = i18n("The folder with your messages cannot be read or written.");
        else
            text = i18n("Sigmo is still shutting down. Try again in a moment.");
    } else if (!error.isEmpty() && state == QLatin1String("startFailed")) {
        // A start error without class: say what happened, keep the text as detail.
        text = i18n("Sigmo could not open your messages.");
        detail = error;
    }
    if (state == m_coreState && text == m_coreError && detail == m_coreErrorDetail)
        return;
    qCInfo(lcUi) << "core state" << state;
    m_coreState = state;
    m_coreError = text;
    m_coreErrorDetail = detail;
    Q_EMIT coreStateChanged();
}

void SigmoApi::setSyncStatus(const QString &state, bool syncing, qint64 lastSync, qint64 nextSync, qint64 retryAt)
{
    if (state == m_syncState && syncing == m_syncing && lastSync == m_lastSync && nextSync == m_nextSync && retryAt == m_retryAt)
        return;
    m_syncState = state;
    m_syncing = syncing;
    m_lastSync = lastSync;
    m_nextSync = nextSync;
    m_retryAt = retryAt;
    Q_EMIT syncStatusChanged();
}

void SigmoApi::refresh()
{
    if (!m_core)
        return;
    applyAccount(ask(QStringLiteral("account")).toObject());
    if (!hasAccount())
        return;
    applyProfile(ask(QStringLiteral("profile")).toObject());
    const QJsonValue opts = ask(QStringLiteral("options"));
    if (opts.isObject()) {
        m_options = opts.toObject().toVariantMap();
        Q_EMIT optionsChanged();
    }
    // The core counts unmuted threads, archived ones included; the event unread_total keeps it current.
    const QJsonValue v = ask(QStringLiteral("unread_total"));
    if (v.isDouble() && v.toInt() != m_unreadTotal) {
        m_unreadTotal = v.toInt();
        Q_EMIT unreadTotalChanged();
    }
    const QJsonObject sync = ask(QStringLiteral("sync_state")).toObject();
    for (auto it = sync.begin(); it != sync.end(); ++it) {
        if (it->isObject())
            applySyncEntry(it.key(), it->toObject().toVariantMap());
        else
            m_initialSync.insert(it.key(), it->toVariant());
    }
    if (!sync.isEmpty())
        Q_EMIT initialSyncChanged();
    m_call->refresh();
    // Temporary mutes end without an event from the core.
    for (const bool archived : {false, true}) {
        for (const QJsonValue &t : ask(QStringLiteral("threads"), {{QStringLiteral("archived"), archived}}).toArray())
            watchMute(t.toObject());
    }
}

qint64 SigmoApi::command(const QString &cmd, QJsonObject fields)
{
    if (!m_core)
        return -1;
    fields.insert(QStringLiteral("cmd"), cmd);
    const qint64 id = m_core->command(fields);
    m_own.insert(id, cmd);
    return id;
}

QJsonValue SigmoApi::ask(const QString &q, QJsonObject fields) const
{
    if (!m_core)
        return {};
    fields.insert(QStringLiteral("q"), q);
    return m_core->query(fields);
}

QStringList SigmoApi::busyCommands() const
{
    return m_core ? m_core->busyCommands() : QStringList();
}

bool SigmoApi::isBusy(const QString &cmd) const
{
    return busyCommands().contains(cmd);
}

void SigmoApi::claim(qint64 id)
{
    if (m_own.contains(id))
        m_claimed.insert(id);
}

void SigmoApi::onResult(const QJsonObject &p)
{
    const qint64 id = p.value(QStringLiteral("id")).toInteger();
    if (!m_own.contains(id))
        return; // sent by the platform side (scheduler, notifications); logged by CoreBackend
    const QString cmd = m_own.take(id);
    const bool claimed = m_claimed.remove(id);
    const bool ok = p.value(QStringLiteral("ok")).toBool();
    const QString error = p.value(QStringLiteral("error")).toString();

    if (id == m_captchaCommand) {
        m_captchaCommand = -1;
        if (ok && !m_sendCaptchaToken.isEmpty()) {
            m_sendCaptchaToken.clear();
            Q_EMIT sendCaptchaChanged();
        }
        Q_EMIT captchaSubmitted(ok, error);
    }
    if (!ok && (cmd == QLatin1String("register_primary") || cmd == QLatin1String("confirm_code")) && !m_registrationAnswered) {
        // Failures before the server was reached (no network, invalid number, no core) come only as result.
        m_registrationStep = QStringLiteral("failed");
        m_registrationMessage = errorText(cmd, error);
        m_registrationInfo = QVariantMap{{QStringLiteral("step"), m_registrationStep}, {QStringLiteral("message"), error}};
        Q_EMIT registrationChanged();
    }
    if (cmd == QLatin1String("link_secondary")) {
        setProvisioningUrl({});
        // Cancelled by the user: no error to show.
        setLinkError(ok || error == QLatin1String("cancelled") ? QString() : errorText(cmd, error));
    }

    Q_EMIT commandFinished(id, ok, error, p.value(QStringLiteral("data")).toObject().toVariantMap());
    if (!ok && !claimed && !showsOwnErrors(cmd)) {
        qCInfo(lcUi) << "command failed:" << cmd << error;
        Q_EMIT commandFailed(id, cmd, error, errorText(cmd, error));
    }
}

QString SigmoApi::errorText(const QString &cmd, const QString &error) const
{
    const QString code = error.section(QLatin1Char(':'), 0, 0).trimmed();
    QString reason;
    if (code == QLatin1String("core_stopped"))
        reason = i18nc("@info command failed", "Sigmo cannot open its messages right now");
    else if (code == QLatin1String("timeout"))
        reason = i18nc("@info command failed", "no answer in time");
    else if (code == QLatin1String("not_registered"))
        reason = i18nc("@info command failed", "this device is not linked");
    else if (code == QLatin1String("rate_limited"))
        reason = i18nc("@info command failed", "too many attempts, please wait a while");
    else if (code == QLatin1String("edit_window_expired"))
        reason = i18nc("@info command failed", "messages can only be changed for 24 hours");
    else if (code == QLatin1String("forbidden"))
        reason = i18nc("@info command failed", "you are not allowed to do this");
    else if (code == QLatin1String("not_member"))
        reason = i18nc("@info command failed", "you are not a member of this group");
    else if (code == QLatin1String("last_admin"))
        reason = i18nc("@info command failed", "choose a new admin first");
    else if (code == QLatin1String("not_found") || code == QLatin1String("message not found"))
        reason = i18nc("@info command failed", "not found");
    else if (code == QLatin1String("invalid_phone") || code == QLatin1String("invalid phone number"))
        reason = i18nc("@info command failed", "the phone number is not valid");
    else if (code == QLatin1String("not_supported"))
        reason = i18nc("@info command failed", "not supported yet");
    else if (code == QLatin1String("wrong_code") || code == QLatin1String("wrong code"))
        reason = i18nc("@info command failed", "the code is wrong");
    else if (code == QLatin1String("registration_lock"))
        reason = i18nc("@info command failed", "the number is protected by a Signal PIN");
    else if (code == QLatin1String("session_expired") || code == QLatin1String("no_registration_session"))
        reason = i18nc("@info command failed", "the verification expired, please start again");
    else if (code == QLatin1String("provisioning_expired"))
        reason = i18nc("@info command failed", "the code expired, show a new one");
    else if (code == QLatin1String("linking_failed") || code == QLatin1String("linking failed"))
        reason = i18nc("@info command failed", "the phone did not complete the linking");
    else if (code == QLatin1String("cancelled"))
        reason = i18nc("@info command failed", "cancelled");
    else if (code == QLatin1String("already_registered"))
        reason = i18nc("@info command failed", "this device is already set up");
    else if (code == QLatin1String("conflict"))
        reason = i18nc("@info command failed", "changed meanwhile, please try again");
    else if (code == QLatin1String("rejected"))
        reason = i18nc("@info command failed", "the server refused it");
    else if (code == QLatin1String("invalid_link"))
        reason = i18nc("@info command failed", "this is not a valid group link");
    else if (code == QLatin1String("link_inactive"))
        reason = i18nc("@info command failed", "the group link is not active, or an admin removed you from the group");
    else if (code == QLatin1String("poll_ended"))
        reason = i18nc("@info command failed", "the poll has ended");
    else if (code == QLatin1String("invalid_time"))
        reason = i18nc("@info command failed", "the time has already passed");
    else if (code == QLatin1String("busy"))
        reason = i18nc("@info command failed", "a call is already running");
    else if (code == QLatin1String("blocked"))
        reason = i18nc("@info command failed", "you blocked this person");
    else if (code == QLatin1String("full"))
        reason = i18nc("@info command failed", "the call has reached its maximum number of participants");
    else if (code == QLatin1String("calls_unavailable"))
        reason = i18nc("@info command failed", "this version of Sigmo cannot make calls");
    else if (code == QLatin1String("unknown_command"))
        reason = i18nc("@info command failed", "not available in this version");
    else
        reason = error;

    QString action;
    if (cmd == QLatin1String("send") || cmd == QLatin1String("schedule_send_now"))
        action = i18nc("@info failed action", "Sending failed");
    else if (cmd.startsWith(QLatin1String("schedule")))
        action = i18nc("@info failed action", "Scheduling the message failed");
    else if (cmd == QLatin1String("react"))
        action = i18nc("@info failed action", "Reaction failed");
    else if (cmd == QLatin1String("edit"))
        action = i18nc("@info failed action", "Editing failed");
    else if (cmd == QLatin1String("delete"))
        action = i18nc("@info failed action", "Deleting failed");
    else if (cmd.startsWith(QLatin1String("call_log_")))
        action = i18nc("@info failed action", "Deleting failed");
    else if (cmd.startsWith(QLatin1String("call_")))
        action = i18nc("@info failed action", "Call failed");
    else if (cmd == QLatin1String("attachment_download"))
        action = i18nc("@info failed action", "Download failed");
    else if (cmd.startsWith(QLatin1String("sticker_")))
        action = i18nc("@info failed action", "Loading the stickers failed");
    else if (cmd.startsWith(QLatin1String("poll_")))
        action = i18nc("@info failed action", "Changing the poll failed");
    else if (cmd == QLatin1String("view_once_open"))
        action = i18nc("@info failed action", "Opening failed");
    else if (cmd == QLatin1String("group_link_info") || cmd == QLatin1String("group_join"))
        action = i18nc("@info failed action", "Joining the group failed");
    else if (cmd.startsWith(QLatin1String("group_")))
        action = i18nc("@info failed action", "Changing the group failed");
    else if (cmd.startsWith(QLatin1String("thread_")) || cmd == QLatin1String("block"))
        action = i18nc("@info failed action", "Changing the chat failed");
    else if (cmd == QLatin1String("profile_set"))
        action = i18nc("@info failed action", "Saving the profile failed");
    else if (cmd == QLatin1String("set_options"))
        action = i18nc("@info failed action", "Saving the setting failed");
    else if (cmd == QLatin1String("contact_lookup"))
        action = i18nc("@info failed action", "Search failed");
    else if (cmd == QLatin1String("link_secondary"))
        action = i18nc("@info failed action", "Linking failed");
    else if (cmd == QLatin1String("register_primary") || cmd == QLatin1String("confirm_code"))
        action = i18nc("@info failed action", "Registration failed");
    else
        action = i18nc("@info failed action", "Action failed");
    return i18nc("@info failed action: reason", "%1: %2", action, reason);
}

void SigmoApi::onEvent(const QString &type, const QJsonObject &p)
{
    if (type == QLatin1String("result")) {
        onResult(p);
    } else if (type == QLatin1String("account_state")) {
        const bool wasRegistered = registered();
        applyAccount(p);
        if (m_accountState != QLatin1String("linking"))
            setProvisioningUrl({});
        if (registered() && !wasRegistered) {
            m_registrationStep.clear();
            m_registrationInfo.clear();
            setLinkError({});
            if (!m_accountError.isEmpty()) {
                m_accountError.clear();
                Q_EMIT accountErrorChanged();
            }
            Q_EMIT registrationChanged();
            refresh();
        }
    } else if (type == QLatin1String("provisioning_url")) {
        setLinkError({});
        setProvisioningUrl(p.value(QStringLiteral("url")).toString());
    } else if (type == QLatin1String("registration")) {
        m_registrationAnswered = true;
        m_registrationInfo = p.toVariantMap();
        m_registrationInfo.remove(QStringLiteral("ev"));
        m_registrationStep = p.value(QStringLiteral("step")).toString();
        m_registrationMessage = p.value(QStringLiteral("message")).toString();
        if (m_registrationStep == QLatin1String("voice_available"))
            m_voiceAvailableAt =
                QDateTime::currentMSecsSinceEpoch() + p.value(QStringLiteral("in_seconds")).toInteger() * 1000;
        qCInfo(lcUi) << "registration step" << m_registrationStep;
        Q_EMIT registrationChanged();
    } else if (type == QLatin1String("connection")) {
        m_connectionState = p.value(QStringLiteral("state")).toString();
        m_connectionError = p.value(QStringLiteral("error")).toString();
        Q_EMIT connectionChanged();
    } else if (type == QLatin1String("unread_total")) {
        const int count = p.value(QStringLiteral("count")).toInt();
        if (count != m_unreadTotal) {
            m_unreadTotal = count;
            Q_EMIT unreadTotalChanged();
        }
    } else if (type == QLatin1String("profile_updated")) {
        applyProfile(p.value(QStringLiteral("profile")).toObject());
    } else if (type == QLatin1String("typing")) {
        const QString thread = p.value(QStringLiteral("thread")).toString();
        const QString author = p.value(QStringLiteral("author")).toString();
        if (p.value(QStringLiteral("started")).toBool())
            m_typing[thread].insert(author, QDateTime::currentDateTime().addMSecs(TypingTimeoutMs));
        else
            m_typing[thread].remove(author);
        if (m_typing.value(thread).isEmpty())
            m_typing.remove(thread);
        if (!m_typing.isEmpty() && !m_typingTimer->isActive())
            m_typingTimer->start();
        Q_EMIT typingChanged(thread);
    } else if (type == QLatin1String("message_new")) {
        // A new message ends the author's typing indicator.
        const auto msg = p.value(QStringLiteral("message")).toObject();
        const QString thread = msg.value(QStringLiteral("thread")).toString();
        const QString author = msg.value(QStringLiteral("author")).toString();
        if (m_typing.contains(thread) && m_typing[thread].remove(author)) {
            if (m_typing[thread].isEmpty())
                m_typing.remove(thread);
            Q_EMIT typingChanged(thread);
        }
    } else if (type == QLatin1String("thread_updated")) {
        watchMute(p.value(QStringLiteral("thread")).toObject());
    } else if (type == QLatin1String("scheduled")) {
        Q_EMIT scheduledChanged(p.value(QStringLiteral("thread")).toString());
    } else if (type == QLatin1String("options")) {
        QVariantMap o = p.toVariantMap();
        o.remove(QStringLiteral("ev"));
        m_options = o;
        Q_EMIT optionsChanged();
    } else if (type == QLatin1String("captcha_required")) {
        // Only the send challenge comes as an event; registration uses the "registration" step.
        if (p.value(QStringLiteral("scope")).toString() == QLatin1String("send")) {
            m_sendCaptchaToken = p.value(QStringLiteral("token")).toString();
            if (m_sendCaptchaToken.isEmpty())
                m_sendCaptchaToken = QStringLiteral("-");
            Q_EMIT sendCaptchaChanged();
        }
    } else if (type == QLatin1String("sync")) {
        QVariantMap entry = p.toVariantMap();
        entry.remove(QStringLiteral("ev"));
        applySyncEntry(entry.take(QStringLiteral("what")).toString(), entry);
        Q_EMIT initialSyncChanged();
    } else if (type == QLatin1String("identity_changed")) {
        Q_EMIT identityChanged(p.value(QStringLiteral("aci")).toString());
    } else if (type == QLatin1String("error")) {
        const QString scope = p.value(QStringLiteral("scope")).toString();
        const QString message = p.value(QStringLiteral("message")).toString();
        qCWarning(lcUi) << "core error" << scope << message;
        if (scope == QLatin1String("account") && message != m_accountError) {
            m_accountError = message;
            Q_EMIT accountErrorChanged();
        }
        Q_EMIT errorOccurred(scope, message);
    }
    Q_EMIT coreEvent(type, p);
}

void SigmoApi::applySyncEntry(const QString &what, const QVariantMap &entry)
{
    if (!what.isEmpty())
        m_initialSync.insert(what, entry);
}

void SigmoApi::applyAccount(const QJsonObject &o)
{
    if (o.isEmpty())
        return;
    m_accountState = o.value(QStringLiteral("state")).toString(QStringLiteral("unregistered"));
    m_number = o.value(QStringLiteral("number")).toString();
    m_aci = o.value(QStringLiteral("aci")).toString();
    m_deviceId = o.value(QStringLiteral("device_id")).toInt();
    m_primary = o.value(QStringLiteral("primary")).toBool();
    if (m_contacts)
        m_contacts->setOwnNumber(m_number);
    Q_EMIT accountChanged();
}

void SigmoApi::applyProfile(const QJsonObject &o)
{
    m_profile = o.toVariantMap();
    const QString name = QStringList{o.value(QStringLiteral("given_name")).toString(),
                                     o.value(QStringLiteral("family_name")).toString()}
                             .join(QLatin1Char(' '))
                             .trimmed();
    m_profile.insert(QStringLiteral("name"), name);
    Q_EMIT profileChanged();
}

void SigmoApi::setProvisioningUrl(const QString &url)
{
    if (url == m_provisioningUrl)
        return;
    m_provisioningUrl = url;
    Q_EMIT provisioningUrlChanged();
}

void SigmoApi::setLinkError(const QString &error)
{
    if (error == m_linkError)
        return;
    m_linkError = error;
    Q_EMIT linkErrorChanged();
}

void SigmoApi::expireTyping()
{
    const auto now = QDateTime::currentDateTime();
    QStringList changed;
    for (auto it = m_typing.begin(); it != m_typing.end();) {
        auto &authors = it.value();
        bool any = false;
        for (auto a = authors.begin(); a != authors.end();) {
            if (a.value() < now) {
                a = authors.erase(a);
                any = true;
            } else {
                ++a;
            }
        }
        if (any)
            changed << it.key();
        if (authors.isEmpty())
            it = m_typing.erase(it);
        else
            ++it;
    }
    if (m_typing.isEmpty())
        m_typingTimer->stop();
    for (const auto &t : changed)
        Q_EMIT typingChanged(t);
}

bool SigmoApi::isMuted(const QVariantMap &thread)
{
    return MessageText::isMuted(thread.value(QStringLiteral("muted_until")).toLongLong());
}

void SigmoApi::watchMute(const QJsonObject &thread)
{
    const qint64 until = thread.value(QStringLiteral("muted_until")).toInteger();
    const QString id = thread.value(QStringLiteral("id")).toString();
    if (id.isEmpty() || until <= QDateTime::currentMSecsSinceEpoch())
        return;
    m_muteEnds[until].insert(id);
    const qint64 first = m_muteEnds.firstKey();
    m_muteTimer->start(int(std::clamp<qint64>(first - QDateTime::currentMSecsSinceEpoch() + 500, 0, 24 * 3600'000)));
}

void SigmoApi::onMuteTimer()
{
    const qint64 now = QDateTime::currentMSecsSinceEpoch();
    QSet<QString> ended;
    while (!m_muteEnds.isEmpty() && m_muteEnds.firstKey() <= now)
        ended.unite(m_muteEnds.take(m_muteEnds.firstKey()));
    // A thread updated like any other: models and pages refresh their copy and see "muted" false.
    for (const QString &id : std::as_const(ended)) {
        const QJsonObject t = ask(QStringLiteral("thread"), {{QStringLiteral("thread"), id}}).toObject();
        if (!t.isEmpty() && !isMuted(t.toVariantMap()))
            Q_EMIT coreEvent(QStringLiteral("thread_updated"), QJsonObject{{QStringLiteral("ev"), QStringLiteral("thread_updated")}, {QStringLiteral("thread"), t}});
    }
    if (!m_muteEnds.isEmpty())
        m_muteTimer->start(int(std::clamp<qint64>(m_muteEnds.firstKey() - now + 500, 0, 24 * 3600'000)));
}

void SigmoApi::setCaptchaToken(const QString &token)
{
    if (token == m_captchaToken)
        return;
    m_captchaToken = token;
    Q_EMIT captchaTokenChanged();
}

QString SigmoApi::captchaUrl() const
{
    return QStringLiteral("https://signalcaptchas.org/registration/generate.html");
}

void SigmoApi::setSettings(QObject *settings)
{
    if (m_settings == settings)
        return;
    m_settings = settings;
    Q_EMIT settingsChanged();
}

void SigmoApi::setActiveThread(const QString &thread)
{
    if (thread == m_activeThread)
        return;
    m_activeThread = thread;
    Q_EMIT activeThreadChanged();
}

void SigmoApi::setWindowActive(bool active)
{
    if (active == m_windowActive)
        return;
    m_windowActive = active;
    Q_EMIT windowActiveChanged();
}

void SigmoApi::openThread(const QString &thread)
{
    Q_EMIT openThreadRequested(thread);
}

void SigmoApi::focusComposer(const QString &thread)
{
    if (thread != m_activeThread)
        Q_EMIT openThreadRequested(thread);
    Q_EMIT composerFocusRequested(thread);
}

void SigmoApi::handleCaptchaUrl(const QString &url)
{
    // The core strips the "signalcaptcha://" prefix itself.
    if (registered() && !m_sendCaptchaToken.isEmpty()) {
        submitCaptcha(url);
        return;
    }
    setCaptchaToken(url.trimmed());
}

QString SigmoApi::sendCaptchaUrl() const
{
    return QStringLiteral("https://signalcaptchas.org/challenge/generate.html");
}

void SigmoApi::setUiSettingsLocation(const QUrl &location)
{
    if (location == m_uiSettingsLocation)
        return;
    m_uiSettingsLocation = location;
    Q_EMIT uiSettingsLocationChanged();
}

void SigmoApi::retryStart()
{
    Q_EMIT retryStartRequested();
}

void SigmoApi::requestDataReset()
{
    Q_EMIT dataResetRequested();
}

void SigmoApi::fetchNow()
{
    Q_EMIT fetchRequested();
}

// ---- commands

qint64 SigmoApi::setOptions(const QVariantMap &changes)
{
    QJsonObject f;
    for (const char *key : {"read_receipts", "typing_indicators", "link_previews", "calls_relay", "calls_when_muted"}) {
        const QString k = QString::fromLatin1(key);
        if (changes.contains(k))
            f.insert(k, changes.value(k).toBool());
    }
    if (changes.contains(QStringLiteral("auto_download_max_bytes")))
        f.insert(QStringLiteral("auto_download_max_bytes"), changes.value(QStringLiteral("auto_download_max_bytes")).toLongLong());
    return command(QStringLiteral("set_options"), f);
}

qint64 SigmoApi::submitCaptcha(const QString &captcha)
{
    QJsonObject f{{QStringLiteral("captcha"), captcha.trimmed()}};
    if (!m_sendCaptchaToken.isEmpty() && m_sendCaptchaToken != QLatin1String("-"))
        f.insert(QStringLiteral("token"), m_sendCaptchaToken);
    m_captchaCommand = command(QStringLiteral("submit_captcha"), f);
    return m_captchaCommand;
}

qint64 SigmoApi::linkSecondary(const QString &deviceName)
{
    setProvisioningUrl({});
    setLinkError({});
    return command(QStringLiteral("link_secondary"), {{QStringLiteral("device_name"), deviceName}});
}

qint64 SigmoApi::cancelLinking()
{
    return command(QStringLiteral("cancel_linking"));
}

qint64 SigmoApi::registerPrimary(const QString &phone, const QString &captcha, const QString &transport)
{
    QJsonObject f{{QStringLiteral("phone"), phone}, {QStringLiteral("transport"), transport}};
    if (!captcha.isEmpty())
        f.insert(QStringLiteral("captcha"), captcha);
    m_registrationAnswered = false;
    return command(QStringLiteral("register_primary"), f);
}

qint64 SigmoApi::confirmCode(const QString &code)
{
    m_registrationAnswered = false;
    return command(QStringLiteral("confirm_code"), {{QStringLiteral("code"), code}});
}

qint64 SigmoApi::logout()
{
    return command(QStringLiteral("logout"));
}

qint64 SigmoApi::requestDevices()
{
    return command(QStringLiteral("devices"));
}

qint64 SigmoApi::unlinkDevice(int deviceId)
{
    return command(QStringLiteral("unlink_device"), {{QStringLiteral("device_id"), deviceId}});
}

void SigmoApi::resetRegistration()
{
    m_registrationStep.clear();
    m_registrationMessage.clear();
    m_registrationInfo.clear();
    m_voiceAvailableAt = 0;
    Q_EMIT registrationChanged();
}

qint64 SigmoApi::requestSync(const QString &what)
{
    return command(QStringLiteral("request_sync"), {{QStringLiteral("what"), what}});
}

qint64 SigmoApi::sendMessage(const QString &thread, const QString &body, const QVariantMap &quote,
                             const QStringList &attachments, const QVariantList &mentions)
{
    QJsonObject f{{QStringLiteral("thread"), thread},
                  {QStringLiteral("body"), body},
                  {QStringLiteral("local_id"), QUuid::createUuid().toString(QUuid::WithoutBraces)}};
    insertQuote(f, quote);
    if (!attachments.isEmpty())
        f.insert(QStringLiteral("attachments"), toArray(attachments));
    if (!mentions.isEmpty())
        f.insert(QStringLiteral("mentions"), QJsonArray::fromVariantList(mentions));
    return command(QStringLiteral("send"), f);
}

qint64 SigmoApi::scheduleMessage(const QString &thread, qint64 at, const QString &body, const QVariantMap &quote,
                                 const QStringList &attachments, const QVariantList &mentions)
{
    QJsonObject f{{QStringLiteral("thread"), thread}, {QStringLiteral("at"), at}, {QStringLiteral("body"), body}};
    insertQuote(f, quote);
    if (!attachments.isEmpty())
        f.insert(QStringLiteral("attachments"), toArray(attachments));
    if (!mentions.isEmpty())
        f.insert(QStringLiteral("mentions"), QJsonArray::fromVariantList(mentions));
    return command(QStringLiteral("schedule"), f);
}

qint64 SigmoApi::updateScheduled(qint64 id, qint64 at, const QString &body, const QVariantList &mentions)
{
    QJsonObject f{{QStringLiteral("id"), id}, {QStringLiteral("body"), body}, {QStringLiteral("mentions"), QJsonArray::fromVariantList(mentions)}};
    if (at > 0)
        f.insert(QStringLiteral("at"), at);
    return command(QStringLiteral("schedule_update"), f);
}

qint64 SigmoApi::deleteScheduled(qint64 id)
{
    return command(QStringLiteral("schedule_delete"), {{QStringLiteral("id"), id}});
}

qint64 SigmoApi::sendScheduledNow(qint64 id)
{
    return command(QStringLiteral("schedule_send_now"), {{QStringLiteral("id"), id}});
}

QVariantList SigmoApi::scheduledMessages(const QString &thread) const
{
    return ask(QStringLiteral("scheduled"), {{QStringLiteral("thread"), thread}}).toArray().toVariantList();
}

qint64 SigmoApi::sendVoiceNote(const QString &thread, const QString &path, const QVariantMap &quote)
{
    QJsonObject f{{QStringLiteral("thread"), thread},
                  {QStringLiteral("body"), QString()},
                  {QStringLiteral("attachments"), QJsonArray{QJsonObject{{QStringLiteral("path"), path}, {QStringLiteral("voice_note"), true}}}},
                  {QStringLiteral("local_id"), QUuid::createUuid().toString(QUuid::WithoutBraces)}};
    insertQuote(f, quote);
    return command(QStringLiteral("send"), f);
}

qint64 SigmoApi::sendSticker(const QString &thread, const QString &packId, int stickerId, const QVariantMap &quote)
{
    QJsonObject f{{QStringLiteral("thread"), thread},
                  {QStringLiteral("sticker"), QJsonObject{{QStringLiteral("pack_id"), packId}, {QStringLiteral("sticker_id"), stickerId}}},
                  {QStringLiteral("local_id"), QUuid::createUuid().toString(QUuid::WithoutBraces)}};
    insertQuote(f, quote);
    return command(QStringLiteral("send"), f);
}

qint64 SigmoApi::requestStickerPacks()
{
    return command(QStringLiteral("sticker_packs"), {});
}

qint64 SigmoApi::installStickerPack(qint64 messageId, int index)
{
    return command(QStringLiteral("sticker_pack_install"), {{QStringLiteral("message_id"), messageId}, {QStringLiteral("index"), index}});
}

qint64 SigmoApi::createPoll(const QString &thread, const QString &question, const QStringList &options, bool multiple)
{
    return command(QStringLiteral("poll_create"), {{QStringLiteral("thread"), thread},
                                               {QStringLiteral("question"), question},
                                               {QStringLiteral("options"), toArray(options)},
                                               {QStringLiteral("multiple"), multiple}});
}

qint64 SigmoApi::votePoll(const QString &thread, const QString &targetAuthor, qint64 targetTs, const QVariantList &options)
{
    return command(QStringLiteral("poll_vote"), {{QStringLiteral("thread"), thread},
                                             {QStringLiteral("target_author"), targetAuthor},
                                             {QStringLiteral("target_ts"), targetTs},
                                             {QStringLiteral("options"), QJsonArray::fromVariantList(options)}});
}

qint64 SigmoApi::endPoll(const QString &thread, qint64 targetTs)
{
    return command(QStringLiteral("poll_end"), {{QStringLiteral("thread"), thread}, {QStringLiteral("target_ts"), targetTs}});
}

qint64 SigmoApi::openViewOnce(qint64 messageId)
{
    return command(QStringLiteral("view_once_open"), {{QStringLiteral("message_id"), messageId}});
}

qint64 SigmoApi::react(const QString &thread, const QString &targetAuthor, qint64 targetTs, const QString &emoji,
                       bool remove)
{
    return command(QStringLiteral("react"), {{QStringLiteral("thread"), thread},
                                         {QStringLiteral("target_author"), targetAuthor},
                                         {QStringLiteral("target_ts"), targetTs},
                                         {QStringLiteral("emoji"), emoji},
                                         {QStringLiteral("remove"), remove}});
}

qint64 SigmoApi::editMessage(const QString &thread, qint64 targetTs, const QString &body, const QVariantList &mentions)
{
    QJsonObject f{{QStringLiteral("thread"), thread}, {QStringLiteral("target_ts"), targetTs}, {QStringLiteral("body"), body}};
    if (!mentions.isEmpty())
        f.insert(QStringLiteral("mentions"), QJsonArray::fromVariantList(mentions));
    return command(QStringLiteral("edit"), f);
}

qint64 SigmoApi::deleteMessage(const QString &thread, const QString &targetAuthor, qint64 targetTs, bool forEveryone)
{
    return command(QStringLiteral("delete"), {{QStringLiteral("thread"), thread},
                                          {QStringLiteral("target_author"), targetAuthor},
                                          {QStringLiteral("target_ts"), targetTs},
                                          {QStringLiteral("scope"), forEveryone ? QStringLiteral("everyone") : QStringLiteral("me")}});
}

qint64 SigmoApi::markRead(const QString &thread, qint64 upToTs)
{
    return command(QStringLiteral("mark_read"), {{QStringLiteral("thread"), thread}, {QStringLiteral("up_to_ts"), upToTs}});
}

qint64 SigmoApi::sendTyping(const QString &thread, bool started)
{
    return command(QStringLiteral("typing"), {{QStringLiteral("thread"), thread}, {QStringLiteral("started"), started}});
}

qint64 SigmoApi::setDraft(const QString &thread, const QString &text)
{
    return command(QStringLiteral("set_draft"), {{QStringLiteral("thread"), thread}, {QStringLiteral("text"), text}});
}

qint64 SigmoApi::downloadAttachment(qint64 messageId, int index)
{
    return command(QStringLiteral("attachment_download"), {{QStringLiteral("message_id"), messageId}, {QStringLiteral("index"), index}});
}

qint64 SigmoApi::deleteThread(const QString &thread)
{
    return command(QStringLiteral("thread_delete"), {{QStringLiteral("thread"), thread}});
}

qint64 SigmoApi::archiveThread(const QString &thread, bool archived)
{
    return command(QStringLiteral("thread_archive"), {{QStringLiteral("thread"), thread}, {QStringLiteral("archived"), archived}});
}

qint64 SigmoApi::muteThread(const QString &thread, qint64 until)
{
    return command(QStringLiteral("thread_mute"), {{QStringLiteral("thread"), thread}, {QStringLiteral("until"), until}});
}

qint64 SigmoApi::setBlocked(const QString &thread, bool blocked)
{
    QJsonObject f{{QStringLiteral("blocked"), blocked}};
    if (thread.startsWith(QLatin1String("g:")))
        f.insert(QStringLiteral("group"), thread);
    else
        f.insert(QStringLiteral("aci"), aciOfThread(thread).isEmpty() ? thread : aciOfThread(thread));
    return command(QStringLiteral("block"), f);
}

qint64 SigmoApi::setExpiry(const QString &thread, int seconds)
{
    return command(QStringLiteral("thread_set_expiry"), {{QStringLiteral("thread"), thread}, {QStringLiteral("seconds"), seconds}});
}

qint64 SigmoApi::createGroup(const QString &title, const QStringList &members, const QString &avatar)
{
    QJsonObject f{{QStringLiteral("title"), title}, {QStringLiteral("members"), toArray(members)}};
    if (!avatar.isEmpty())
        f.insert(QStringLiteral("avatar"), avatar);
    return command(QStringLiteral("group_create"), f);
}

qint64 SigmoApi::updateGroup(const QString &group, const QVariantMap &changes)
{
    QJsonObject f = QJsonObject::fromVariantMap(changes);
    f.insert(QStringLiteral("group"), group);
    return command(QStringLiteral("group_update"), f);
}

qint64 SigmoApi::addGroupMembers(const QString &group, const QStringList &members)
{
    return command(QStringLiteral("group_add_members"), {{QStringLiteral("group"), group}, {QStringLiteral("members"), toArray(members)}});
}

qint64 SigmoApi::removeGroupMember(const QString &group, const QString &member)
{
    return command(QStringLiteral("group_remove_member"), {{QStringLiteral("group"), group}, {QStringLiteral("member"), member}});
}

qint64 SigmoApi::leaveGroup(const QString &group, const QString &newAdmin)
{
    QJsonObject f{{QStringLiteral("group"), group}};
    if (!newAdmin.isEmpty())
        f.insert(QStringLiteral("new_admin"), newAdmin);
    return command(QStringLiteral("group_leave"), f);
}

qint64 SigmoApi::answerJoinRequest(const QString &group, const QString &member, bool approve)
{
    return command(QStringLiteral("group_answer_request"),
               {{QStringLiteral("group"), group}, {QStringLiteral("member"), member}, {QStringLiteral("approve"), approve}});
}

qint64 SigmoApi::groupLinkInfo(const QString &link)
{
    return command(QStringLiteral("group_link_info"), {{QStringLiteral("link"), link.trimmed()}});
}

qint64 SigmoApi::joinGroup(const QString &link)
{
    return command(QStringLiteral("group_join"), {{QStringLiteral("link"), link.trimmed()}});
}

qint64 SigmoApi::cancelJoinRequest(const QString &group)
{
    return command(QStringLiteral("group_join_cancel"), {{QStringLiteral("group"), group}});
}

bool SigmoApi::isGroupLink(const QString &text) const
{
    const QString t = text.trimmed();
    return t.startsWith(QLatin1String("https://signal.group/#")) || t.startsWith(QLatin1String("sgnl://signal.group/#"));
}

void SigmoApi::openLink(const QString &url)
{
    if (isGroupLink(url))
        handleGroupLink(url);
    else
        QDesktopServices::openUrl(QUrl(url));
}

void SigmoApi::handleGroupLink(const QString &url)
{
    m_groupLink = url.trimmed();
    Q_EMIT groupLinkRequested();
}

QString SigmoApi::takeGroupLink()
{
    return std::exchange(m_groupLink, QString());
}

qint64 SigmoApi::setProfile(const QVariantMap &changes)
{
    return command(QStringLiteral("profile_set"), QJsonObject::fromVariantMap(changes));
}

qint64 SigmoApi::lookupContact(const QString &phoneOrUsername)
{
    const QString s = phoneOrUsername.trimmed();
    if (PhoneNumbers::looksLikeNumber(s)) {
        const QString e164 = PhoneNumbers::toE164(s, defaultCountryCode());
        return command(QStringLiteral("contact_lookup"), {{QStringLiteral("phone"), e164.isEmpty() ? s : e164}});
    }
    QString user = s;
    if (user.startsWith(QLatin1Char('@')))
        user.remove(0, 1);
    return command(QStringLiteral("contact_lookup"), {{QStringLiteral("username"), user}});
}

qint64 SigmoApi::setVerified(const QString &aci, bool verified)
{
    return command(QStringLiteral("verify_identity"), {{QStringLiteral("aci"), aci}, {QStringLiteral("verified"), verified}});
}

// ---- queries

QVariantMap SigmoApi::thread(const QString &thread) const
{
    return resolveThread(ask(QStringLiteral("thread"), {{QStringLiteral("thread"), thread}}).toObject().toVariantMap());
}

QVariantMap SigmoApi::group(const QString &group) const
{
    return ask(QStringLiteral("group"), {{QStringLiteral("group"), group}}).toObject().toVariantMap();
}

QVariantMap SigmoApi::identity(const QString &aci) const
{
    return ask(QStringLiteral("identity"), {{QStringLiteral("aci"), aci}}).toObject().toVariantMap();
}

QVariantMap SigmoApi::contact(const QString &aci) const
{
    const ContactDirectory::Contact c = m_contacts ? m_contacts->contact(aci) : ContactDirectory::Contact{};
    if (c.isEmpty())
        return {};
    return {{QStringLiteral("aci"), c.aci},           {QStringLiteral("name"), c.name},     {QStringLiteral("number"), c.number},
            {QStringLiteral("username"), c.username}, {QStringLiteral("avatar"), c.avatar}, {QStringLiteral("about"), c.about},
            {QStringLiteral("about_emoji"), c.aboutEmoji}, {QStringLiteral("blocked"), c.blocked}};
}

QVariantMap SigmoApi::storageUsage() const
{
    return ask(QStringLiteral("storage")).toObject().toVariantMap();
}

QString SigmoApi::threadForContact(const QString &aci) const
{
    return QStringLiteral("c:") + aci;
}

QString SigmoApi::aciOfThread(const QString &thread) const
{
    return thread.startsWith(QLatin1String("c:")) ? thread.mid(2) : QString();
}

QString SigmoApi::displayName(const QString &aci) const
{
    if (aci == m_aci)
        return i18nc("the user themself", "You");
    return contactName(aci);
}

QString SigmoApi::contactName(const QString &aci, const QString &coreName) const
{
    return m_contacts ? m_contacts->displayName(aci, coreName) : coreName;
}

QString SigmoApi::contactAvatar(const QString &aci, const QString &coreAvatar) const
{
    return m_contacts ? m_contacts->avatar(aci, coreAvatar) : coreAvatar;
}

QVariantMap SigmoApi::resolveThread(QVariantMap t) const
{
    if (t.isEmpty())
        return t;
    const QString id = t.value(QStringLiteral("id")).toString();
    t.insert(QStringLiteral("muted"), isMuted(t));
    if (m_contacts)
        t.insert(QStringLiteral("title"), m_contacts->threadTitle(id, t.value(QStringLiteral("title")).toString()));
    const QString aci = aciOfThread(id);
    if (!aci.isEmpty())
        t.insert(QStringLiteral("avatar"), contactAvatar(aci, t.value(QStringLiteral("avatar")).toString()));
    return t;
}

QString SigmoApi::formatSnippet(const QString &snippet, const QString &kind, const QVariantList &mentions) const
{
    if (kind.isEmpty() && mentions.isEmpty())
        return MessageText::snippet(snippet);
    return MessageText::snippet(snippet, kind, mentions, [this](const QString &aci) { return mentionName(aci); });
}

QVariantMap SigmoApi::displayText(const QString &body, const QVariantList &mentions, const QVariantList &styles) const
{
    const auto d = MessageText::displayText(body, mentions, styles, [this](const QString &aci) { return mentionName(aci); });
    return {{QStringLiteral("text"), d.text}, {QStringLiteral("mentions"), d.mentions}, {QStringLiteral("styles"), d.styles}};
}

QString SigmoApi::mentionName(const QString &aci) const
{
    if (aci == m_aci) {
        const QString own = QStringList{m_profile.value(QStringLiteral("given_name")).toString(),
                                        m_profile.value(QStringLiteral("family_name")).toString()}
                                .join(QLatin1Char(' '))
                                .trimmed();
        return own.isEmpty() ? i18nc("the user themself", "You") : own;
    }
    return contactName(aci);
}

// ---- phone book

bool SigmoApi::phoneBookActive() const
{
    return m_contacts && m_contacts->phoneBookActive();
}

QString SigmoApi::phoneBookName(const QString &e164) const
{
    return m_contacts ? m_contacts->phoneBookName(e164) : QString();
}

QString SigmoApi::phoneBookPhoto(const QString &e164) const
{
    return m_contacts ? m_contacts->phoneBookPhotoUrl(e164) : QString();
}

QStringList SigmoApi::typingNames(const QString &thread) const
{
    QStringList names;
    const auto authors = m_typing.value(thread);
    for (auto it = authors.cbegin(); it != authors.cend(); ++it)
        names << displayName(it.key());
    names.sort();
    return names;
}

// ---- helpers

QColor SigmoApi::avatarColor(const QString &key) const
{
    // Muted, readable colors that work with white initials in light and dark themes.
    static const QColor palette[] = {
        QColor(0x3b, 0x6e, 0xd8), QColor(0x2e, 0x8b, 0x7a), QColor(0xc2, 0x5b, 0x2f), QColor(0x8a, 0x4f, 0xc7),
        QColor(0xc0, 0x3d, 0x6b), QColor(0x4f, 0x8a, 0x2e), QColor(0x2f, 0x86, 0xb4), QColor(0xb0, 0x7a, 0x12),
        QColor(0x6b, 0x5b, 0xd6), QColor(0xa8, 0x45, 0x45), QColor(0x1f, 0x7a, 0x5c), QColor(0x7a, 0x6a, 0x58),
    };
    // FNV-1a: stable across runs and platforms.
    quint32 h = 2166136261u;
    for (const QChar c : key) {
        h ^= c.unicode();
        h *= 16777619u;
    }
    return palette[h % (sizeof(palette) / sizeof(palette[0]))];
}

QString SigmoApi::formatListTime(qint64 ms) const
{
    if (ms <= 0)
        return {};
    const auto dt = QDateTime::fromMSecsSinceEpoch(ms);
    const auto today = QDate::currentDate();
    const QLocale locale;
    if (dt.date() == today)
        return locale.toString(dt.time(), QLocale::ShortFormat);
    if (dt.date() == today.addDays(-1))
        return i18n("Yesterday");
    if (dt.date().daysTo(today) < 7)
        return locale.dayName(dt.date().dayOfWeek(), QLocale::ShortFormat);
    if (dt.date().year() == today.year())
        return locale.toString(dt.date(), locale.dateFormat(QLocale::ShortFormat).remove(QRegularExpression(QStringLiteral("[^dM]*y+[^dM]*"))));
    return locale.toString(dt.date(), QLocale::ShortFormat);
}

QString SigmoApi::formatTime(qint64 ms) const
{
    return QLocale().toString(QDateTime::fromMSecsSinceEpoch(ms).time(), QLocale::ShortFormat);
}

QString SigmoApi::formatDay(qint64 ms) const
{
    const auto date = QDateTime::fromMSecsSinceEpoch(ms).date();
    const auto today = QDate::currentDate();
    const QLocale locale;
    if (date == today)
        return i18n("Today");
    if (date == today.addDays(-1))
        return i18n("Yesterday");
    if (date.daysTo(today) < 7)
        return locale.dayName(date.dayOfWeek(), QLocale::LongFormat);
    if (date.year() == today.year())
        return locale.toString(date, QStringLiteral("dddd, d. MMMM"));
    return locale.toString(date, QLocale::LongFormat);
}

QString SigmoApi::formatDateTime(qint64 ms) const
{
    return QLocale().toString(QDateTime::fromMSecsSinceEpoch(ms), QLocale::ShortFormat);
}

QString SigmoApi::formatSize(qint64 bytes) const
{
    return QLocale().formattedDataSize(bytes, 1);
}

QString SigmoApi::formatMuteUntil(qint64 until) const
{
    if (until == 0)
        return {};
    if (until < 0)
        return i18n("Muted");
    if (until < QDateTime::currentMSecsSinceEpoch())
        return {};
    return i18nc("@info muted until <time>", "Muted until %1", formatDateTime(until));
}

QString SigmoApi::formatExpiry(int seconds) const
{
    if (seconds <= 0)
        return i18nc("disappearing messages", "Off");
    if (seconds % (7 * 86400) == 0)
        return i18np("%1 week", "%1 weeks", seconds / (7 * 86400));
    if (seconds % 86400 == 0)
        return i18np("%1 day", "%1 days", seconds / 86400);
    if (seconds % 3600 == 0)
        return i18np("%1 hour", "%1 hours", seconds / 3600);
    if (seconds % 60 == 0)
        return i18np("%1 minute", "%1 minutes", seconds / 60);
    return i18np("%1 second", "%1 seconds", seconds);
}

QVariantList SigmoApi::expiryChoices() const
{
    QVariantList out;
    for (int s : {0, 30, 300, 3600, 8 * 3600, 86400, 7 * 86400, 28 * 86400})
        out.append(QVariantMap{{QStringLiteral("seconds"), s}, {QStringLiteral("text"), formatExpiry(s)}});
    return out;
}

QString SigmoApi::toE164(const QString &countryCode, const QString &number) const
{
    return PhoneNumbers::toE164(number, countryCode);
}

QString SigmoApi::localPath(const QUrl &url) const
{
    return url.isLocalFile() ? url.toLocalFile() : url.toString();
}

QUrl SigmoApi::fileUrl(const QString &path) const
{
    return path.isEmpty() ? QUrl() : QUrl::fromLocalFile(path);
}

void SigmoApi::copyToClipboard(const QString &text) const
{
    if (auto *cb = QGuiApplication::clipboard())
        cb->setText(text);
}

QString SigmoApi::formatPhone(const QString &e164) const
{
    return PhoneNumbers::format(e164);
}

QVariantList SigmoApi::countryCodes() const
{
    QVariantList out;
    for (const PhoneNumbers::Country &c : PhoneNumbers::countries())
        out.append(QVariantMap{{QStringLiteral("name"), c.name}, {QStringLiteral("code"), c.code}, {QStringLiteral("iso"), c.iso}});
    return out;
}

QString SigmoApi::defaultCountryCode() const
{
    return m_contacts ? m_contacts->defaultCallingCode() : PhoneNumbers::localeCallingCode();
}

bool SigmoApi::perfOff(const QString &name) const
{
    return PerfDiagnostics::off(name);
}

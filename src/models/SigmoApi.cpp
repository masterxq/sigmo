// SPDX-License-Identifier: AGPL-3.0-or-later
#include "SigmoApi.h"

#include "bridge/CoreBackend.h"

#include <KLocalizedString>

#include <QClipboard>
#include <QGuiApplication>
#include <QJsonArray>
#include <QLocale>
#include <QRegularExpression>
#include <QTimer>
#include <QUrl>

namespace
{
SigmoApi *s_instance = nullptr;
constexpr int TypingTimeoutMs = 15000;

QJsonArray toArray(const QStringList &list)
{
    QJsonArray a;
    for (const auto &s : list)
        a.append(s);
    return a;
}
}

SigmoApi::SigmoApi(CoreBackend *core, QObject *parent)
    : QObject(parent)
    , m_core(core)
{
    s_instance = this;
    m_typingTimer = new QTimer(this);
    m_typingTimer->setInterval(1000);
    connect(m_typingTimer, &QTimer::timeout, this, &SigmoApi::expireTyping);
    if (m_core)
        connect(m_core, &CoreBackend::event, this, &SigmoApi::onEvent);
    // The app reports start-up failures through errorOccurred: "database" (the databases do not open with their
    // key) and "keychain" (the key could not be read from the wallet).
    connect(this, &SigmoApi::errorOccurred, this, [this](const QString &scope, const QString &message) {
        const QString text = message.isEmpty() ? QStringLiteral("?") : message;
        if (scope == QLatin1String("database") && text != m_databaseError) {
            m_databaseError = text;
            Q_EMIT databaseErrorChanged();
        } else if (scope == QLatin1String("keychain") && text != m_keyError) {
            m_keyError = text;
            Q_EMIT keyErrorChanged();
        }
    });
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

void SigmoApi::refresh()
{
    if (!m_core)
        return;
    applyAccount(ask(QStringLiteral("account")).toObject());
    if (registered()) {
        applyProfile(ask(QStringLiteral("profile")).toObject());
        const QJsonValue opts = ask(QStringLiteral("options"));
        if (opts.isObject() && !opts.toObject().contains(QStringLiteral("error"))) {
            m_options = opts.toObject().toVariantMap();
            Q_EMIT optionsChanged();
        }
        loadContacts();
        // The core counts unmuted threads, archived ones included; the event unread_total keeps it current.
        const QJsonValue v = ask(QStringLiteral("unread_total"));
        const int total = v.isDouble() ? v.toInt() : m_unreadTotal;
        if (total != m_unreadTotal) {
            m_unreadTotal = total;
            Q_EMIT unreadTotalChanged();
        }
    }
}

qint64 SigmoApi::run(const QString &cmd, QJsonObject fields)
{
    if (!m_core)
        return -1;
    fields.insert(QStringLiteral("cmd"), cmd);
    return m_core->command(fields);
}

QJsonValue SigmoApi::ask(const QString &q, QJsonObject fields) const
{
    if (!m_core)
        return {};
    fields.insert(QStringLiteral("q"), q);
    return m_core->query(fields);
}

void SigmoApi::onEvent(const QString &type, const QJsonObject &p)
{
    if (type == QLatin1String("result")) {
        const qint64 id = p.value(QStringLiteral("id")).toInteger();
        if (id == m_captchaCommand) {
            m_captchaCommand = -1;
            const bool ok = p.value(QStringLiteral("ok")).toBool();
            if (ok && !m_sendCaptchaToken.isEmpty()) {
                m_sendCaptchaToken.clear();
                Q_EMIT sendCaptchaChanged();
            }
            Q_EMIT captchaSubmitted(ok, p.value(QStringLiteral("error")).toString());
        }
        Q_EMIT commandFinished(p.value(QStringLiteral("id")).toInteger(), p.value(QStringLiteral("ok")).toBool(),
                               p.value(QStringLiteral("error")).toString(),
                               p.value(QStringLiteral("data")).toObject().toVariantMap());
    } else if (type == QLatin1String("account_state")) {
        const bool wasRegistered = registered();
        applyAccount(p);
        if (registered() && !wasRegistered) {
            m_provisioningUrl.clear();
            m_registrationStep.clear();
            Q_EMIT provisioningUrlChanged();
            Q_EMIT registrationChanged();
            refresh();
        }
    } else if (type == QLatin1String("provisioning_url")) {
        m_provisioningUrl = p.value(QStringLiteral("url")).toString();
        Q_EMIT provisioningUrlChanged();
    } else if (type == QLatin1String("registration")) {
        m_registrationStep = p.value(QStringLiteral("step")).toString();
        m_registrationMessage = p.value(QStringLiteral("message")).toString();
        if (m_registrationStep == QLatin1String("voice_available"))
            m_voiceAvailableAt =
                QDateTime::currentMSecsSinceEpoch() + p.value(QStringLiteral("in_seconds")).toInteger() * 1000;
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
        if (!author.isEmpty() && !m_contacts.contains(author) && author != m_aci)
            loadContacts();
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
    } else if (type == QLatin1String("identity_changed")) {
        Q_EMIT identityChanged(p.value(QStringLiteral("aci")).toString());
    } else if (type == QLatin1String("call_incoming")) {
        Q_EMIT callIncoming(p.value(QStringLiteral("thread")).toString(), p.value(QStringLiteral("video")).toBool());
    } else if (type == QLatin1String("error")) {
        Q_EMIT errorOccurred(p.value(QStringLiteral("scope")).toString(), p.value(QStringLiteral("message")).toString());
    } else if (type == QLatin1String("thread_updated")) {
        // Contacts found by lookup show up first as a thread.
        const auto t = p.value(QStringLiteral("thread")).toObject();
        const QString aci = aciOfThread(t.value(QStringLiteral("id")).toString());
        if (!aci.isEmpty() && !m_contacts.contains(aci))
            loadContacts();
    }
    Q_EMIT coreEvent(type, p);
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

void SigmoApi::loadContacts()
{
    m_contacts.clear();
    for (const auto &c : ask(QStringLiteral("contacts")).toArray()) {
        const auto m = c.toObject().toVariantMap();
        m_contacts.insert(m.value(QStringLiteral("aci")).toString(), m);
    }
    Q_EMIT contactsChanged();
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
    QString token = url.trimmed();
    const QString scheme = QStringLiteral("signalcaptcha://");
    if (token.startsWith(scheme, Qt::CaseInsensitive))
        token = token.mid(scheme.size());
    while (token.endsWith(QLatin1Char('/')))
        token.chop(1);
    if (registered() && !m_sendCaptchaToken.isEmpty()) {
        submitCaptcha(token);
        return;
    }
    setCaptchaToken(token);
}

QString SigmoApi::sendCaptchaUrl() const
{
    return QStringLiteral("https://signalcaptchas.org/challenge/generate.html");
}

qint64 SigmoApi::setOptions(const QVariantMap &changes)
{
    QJsonObject f;
    for (const char *key : {"read_receipts", "typing_indicators", "link_previews"}) {
        const QString k = QString::fromLatin1(key);
        if (changes.contains(k))
            f.insert(k, changes.value(k).toBool());
    }
    return run(QStringLiteral("set_options"), f);
}

qint64 SigmoApi::submitCaptcha(const QString &captcha)
{
    QString value = captcha.trimmed();
    const QString scheme = QStringLiteral("signalcaptcha://");
    if (value.startsWith(scheme, Qt::CaseInsensitive))
        value = value.mid(scheme.size());
    while (value.endsWith(QLatin1Char('/')))
        value.chop(1);
    QJsonObject f{{QStringLiteral("captcha"), value}};
    if (!m_sendCaptchaToken.isEmpty() && m_sendCaptchaToken != QLatin1String("-"))
        f.insert(QStringLiteral("token"), m_sendCaptchaToken);
    m_captchaCommand = run(QStringLiteral("submit_captcha"), f);
    return m_captchaCommand;
}

void SigmoApi::setUiSettingsLocation(const QUrl &location)
{
    if (location == m_uiSettingsLocation)
        return;
    m_uiSettingsLocation = location;
    Q_EMIT uiSettingsLocationChanged();
}

void SigmoApi::retryKey()
{
    if (!m_keyError.isEmpty()) {
        m_keyError.clear();
        Q_EMIT keyErrorChanged();
    }
    Q_EMIT keyRetryRequested();
}

void SigmoApi::requestDataReset()
{
    if (!m_databaseError.isEmpty()) {
        m_databaseError.clear();
        Q_EMIT databaseErrorChanged();
    }
    Q_EMIT dataResetRequested();
}

// ---- commands

qint64 SigmoApi::linkSecondary(const QString &deviceName)
{
    m_provisioningUrl.clear();
    Q_EMIT provisioningUrlChanged();
    return run(QStringLiteral("link_secondary"), {{QStringLiteral("device_name"), deviceName}});
}

qint64 SigmoApi::registerPrimary(const QString &phone, const QString &captcha, const QString &transport)
{
    QJsonObject f{{QStringLiteral("phone"), phone}, {QStringLiteral("transport"), transport}};
    if (!captcha.isEmpty())
        f.insert(QStringLiteral("captcha"), captcha);
    return run(QStringLiteral("register_primary"), f);
}

qint64 SigmoApi::confirmCode(const QString &code, const QString &pin)
{
    QJsonObject f{{QStringLiteral("code"), code}};
    if (!pin.isEmpty())
        f.insert(QStringLiteral("pin"), pin);
    return run(QStringLiteral("confirm_code"), f);
}

qint64 SigmoApi::setPin(const QString &pin)
{
    return run(QStringLiteral("set_pin"), {{QStringLiteral("pin"), pin}});
}

qint64 SigmoApi::logout()
{
    return run(QStringLiteral("logout"));
}

qint64 SigmoApi::requestDevices()
{
    return run(QStringLiteral("devices"));
}

qint64 SigmoApi::unlinkDevice(int deviceId)
{
    return run(QStringLiteral("unlink_device"), {{QStringLiteral("device_id"), deviceId}});
}

void SigmoApi::resetRegistration()
{
    m_registrationStep.clear();
    m_registrationMessage.clear();
    m_voiceAvailableAt = 0;
    Q_EMIT registrationChanged();
}

qint64 SigmoApi::sendMessage(const QString &thread, const QString &body, const QVariantMap &quote,
                             const QStringList &attachments)
{
    QJsonObject f{{QStringLiteral("thread"), thread},
                  {QStringLiteral("body"), body},
                  {QStringLiteral("local_id"), QString::number(QDateTime::currentMSecsSinceEpoch())}};
    if (!quote.isEmpty())
        f.insert(QStringLiteral("quote"), QJsonObject{{QStringLiteral("author"), quote.value(QStringLiteral("author")).toString()},
                                                      {QStringLiteral("ts"), quote.value(QStringLiteral("ts")).toLongLong()}});
    if (!attachments.isEmpty())
        f.insert(QStringLiteral("attachments"), toArray(attachments));
    return run(QStringLiteral("send"), f);
}

qint64 SigmoApi::react(const QString &thread, const QString &targetAuthor, qint64 targetTs, const QString &emoji,
                       bool remove)
{
    return run(QStringLiteral("react"), {{QStringLiteral("thread"), thread},
                                         {QStringLiteral("target_author"), targetAuthor},
                                         {QStringLiteral("target_ts"), targetTs},
                                         {QStringLiteral("emoji"), emoji},
                                         {QStringLiteral("remove"), remove}});
}

qint64 SigmoApi::editMessage(const QString &thread, qint64 targetTs, const QString &body)
{
    return run(QStringLiteral("edit"),
               {{QStringLiteral("thread"), thread}, {QStringLiteral("target_ts"), targetTs}, {QStringLiteral("body"), body}});
}

qint64 SigmoApi::deleteMessage(const QString &thread, const QString &targetAuthor, qint64 targetTs, bool forEveryone)
{
    return run(QStringLiteral("delete"), {{QStringLiteral("thread"), thread},
                                          {QStringLiteral("target_author"), targetAuthor},
                                          {QStringLiteral("target_ts"), targetTs},
                                          {QStringLiteral("scope"), forEveryone ? QStringLiteral("everyone") : QStringLiteral("me")}});
}

qint64 SigmoApi::markRead(const QString &thread, qint64 upToTs)
{
    return run(QStringLiteral("mark_read"), {{QStringLiteral("thread"), thread}, {QStringLiteral("up_to_ts"), upToTs}});
}

void SigmoApi::sendTyping(const QString &thread, bool started)
{
    run(QStringLiteral("typing"), {{QStringLiteral("thread"), thread}, {QStringLiteral("started"), started}});
}

qint64 SigmoApi::setDraft(const QString &thread, const QString &text)
{
    return run(QStringLiteral("set_draft"), {{QStringLiteral("thread"), thread}, {QStringLiteral("text"), text}});
}

qint64 SigmoApi::downloadAttachment(qint64 messageId, int index)
{
    return run(QStringLiteral("attachment_download"), {{QStringLiteral("message_id"), messageId}, {QStringLiteral("index"), index}});
}

qint64 SigmoApi::deleteThread(const QString &thread)
{
    return run(QStringLiteral("thread_delete"), {{QStringLiteral("thread"), thread}});
}

qint64 SigmoApi::archiveThread(const QString &thread, bool archived)
{
    return run(QStringLiteral("thread_archive"), {{QStringLiteral("thread"), thread}, {QStringLiteral("archived"), archived}});
}

qint64 SigmoApi::muteThread(const QString &thread, qint64 until)
{
    return run(QStringLiteral("thread_mute"), {{QStringLiteral("thread"), thread}, {QStringLiteral("until"), until}});
}

qint64 SigmoApi::setBlocked(const QString &thread, bool blocked)
{
    QJsonObject f{{QStringLiteral("blocked"), blocked}};
    if (thread.startsWith(QLatin1String("g:")))
        f.insert(QStringLiteral("group"), thread);
    else
        f.insert(QStringLiteral("aci"), aciOfThread(thread).isEmpty() ? thread : aciOfThread(thread));
    return run(QStringLiteral("block"), f);
}

qint64 SigmoApi::setExpiry(const QString &thread, int seconds)
{
    return run(QStringLiteral("thread_set_expiry"), {{QStringLiteral("thread"), thread}, {QStringLiteral("seconds"), seconds}});
}

int SigmoApi::expireTimer(const QString &thread) const
{
    const QJsonObject t = ask(QStringLiteral("thread"), {{QStringLiteral("thread"), thread}}).toObject();
    if (t.contains(QStringLiteral("expire_timer")))
        return t.value(QStringLiteral("expire_timer")).toInt();
    const QJsonArray list = ask(QStringLiteral("messages"), {{QStringLiteral("thread"), thread}, {QStringLiteral("limit"), 100}}).toArray();
    static const QRegularExpression code(QStringLiteral("^expire_timer:(\\d+)$"));
    for (qsizetype i = list.size() - 1; i >= 0; --i) {
        const QJsonObject m = list.at(i).toObject();
        if (m.value(QStringLiteral("kind")).toString() == QLatin1String("system")) {
            const auto match = code.match(m.value(QStringLiteral("body")).toString());
            if (match.hasMatch())
                return match.captured(1).toInt();
            continue;
        }
        if (m.value(QStringLiteral("kind")).toString() == QLatin1String("text") && !m.value(QStringLiteral("deleted")).toBool())
            return m.value(QStringLiteral("expires_in")).toInt();
    }
    return 0;
}

qint64 SigmoApi::createGroup(const QString &title, const QStringList &members, const QString &avatar)
{
    QJsonObject f{{QStringLiteral("title"), title}, {QStringLiteral("members"), toArray(members)}};
    if (!avatar.isEmpty())
        f.insert(QStringLiteral("avatar"), avatar);
    return run(QStringLiteral("group_create"), f);
}

qint64 SigmoApi::updateGroup(const QString &group, const QVariantMap &changes)
{
    QJsonObject f = QJsonObject::fromVariantMap(changes);
    f.insert(QStringLiteral("group"), group);
    return run(QStringLiteral("group_update"), f);
}

qint64 SigmoApi::addGroupMembers(const QString &group, const QStringList &members)
{
    return run(QStringLiteral("group_add_members"), {{QStringLiteral("group"), group}, {QStringLiteral("members"), toArray(members)}});
}

qint64 SigmoApi::removeGroupMember(const QString &group, const QString &member)
{
    return run(QStringLiteral("group_remove_member"), {{QStringLiteral("group"), group}, {QStringLiteral("member"), member}});
}

qint64 SigmoApi::leaveGroup(const QString &group)
{
    return run(QStringLiteral("group_leave"), {{QStringLiteral("group"), group}});
}

qint64 SigmoApi::setProfile(const QVariantMap &changes)
{
    return run(QStringLiteral("profile_set"), QJsonObject::fromVariantMap(changes));
}

qint64 SigmoApi::lookupContact(const QString &phoneOrUsername)
{
    const QString s = phoneOrUsername.trimmed();
    static const QRegularExpression phoneLike(QStringLiteral("^\\+?[0-9 ()/-]+$"));
    if (phoneLike.match(s).hasMatch()) {
        QString digits = s;
        digits.remove(QRegularExpression(QStringLiteral("[^0-9+]")));
        return run(QStringLiteral("contact_lookup"), {{QStringLiteral("phone"), digits}});
    }
    QString user = s;
    if (user.startsWith(QLatin1Char('@')))
        user.remove(0, 1);
    return run(QStringLiteral("contact_lookup"), {{QStringLiteral("username"), user}});
}

qint64 SigmoApi::setVerified(const QString &aci, bool verified)
{
    return run(QStringLiteral("verify_identity"), {{QStringLiteral("aci"), aci}, {QStringLiteral("verified"), verified}});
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
    return m_contacts.value(aci);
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
    const auto c = m_contacts.value(aci);
    const QString number = c.value(QStringLiteral("number")).toString();
    const QString book = phoneBookName(number);
    if (!book.isEmpty())
        return book;
    static const QRegularExpression e164(QStringLiteral("^\\+[0-9]{6,15}$"));
    if (!coreName.isEmpty() && e164.match(coreName).hasMatch())
        return formatPhone(coreName);
    if (!coreName.isEmpty() && !looksLikeUuid(coreName))
        return coreName;
    const QString name = c.value(QStringLiteral("name")).toString();
    if (!name.isEmpty() && !looksLikeUuid(name))
        return name;
    if (!number.isEmpty())
        return formatPhone(number);
    const QString user = c.value(QStringLiteral("username")).toString();
    if (!user.isEmpty())
        return QLatin1Char('@') + user;
    return i18nc("contact without name or number", "Unknown");
}

QString SigmoApi::contactAvatar(const QString &aci, const QString &coreAvatar) const
{
    if (!coreAvatar.isEmpty())
        return coreAvatar;
    const auto c = m_contacts.value(aci);
    const QString avatar = c.value(QStringLiteral("avatar")).toString();
    if (!avatar.isEmpty())
        return avatar;
    return phoneBookPhoto(c.value(QStringLiteral("number")).toString());
}

QVariantMap SigmoApi::resolveThread(QVariantMap t) const
{
    const QString id = t.value(QStringLiteral("id")).toString();
    const QString aci = aciOfThread(id);
    if (aci.isEmpty() || t.isEmpty())
        return t;
    t.insert(QStringLiteral("title"), contactName(aci, t.value(QStringLiteral("title")).toString()));
    t.insert(QStringLiteral("avatar"), contactAvatar(aci, t.value(QStringLiteral("avatar")).toString()));
    return t;
}

bool SigmoApi::looksLikeUuid(const QString &s)
{
    static const QRegularExpression uuid(
        QStringLiteral("^(PNI:)?[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"));
    return s.size() >= 36 && uuid.match(s).hasMatch();
}

bool SigmoApi::looksLikeMimeType(const QString &s)
{
    static const QRegularExpression mime(QStringLiteral("^(application|audio|font|image|message|model|multipart|text|video)/[A-Za-z0-9.+_-]+$"));
    return s.size() < 128 && mime.match(s).hasMatch();
}

QString SigmoApi::formatSnippet(const QString &snippet) const
{
    if (!looksLikeMimeType(snippet))
        return snippet;
    const QString type = snippet.section(QLatin1Char('/'), 0, 0);
    if (snippet == QLatin1String("image/webp"))
        return i18nc("chat list, last message is a sticker", "Sticker");
    if (snippet == QLatin1String("image/gif"))
        return i18nc("chat list, last message is an animation", "GIF");
    if (type == QLatin1String("image"))
        return i18nc("chat list, last message is a picture", "📷 Photo");
    if (type == QLatin1String("video"))
        return i18nc("chat list, last message is a video", "🎥 Video");
    if (snippet == QLatin1String("audio/aac"))
        return i18nc("chat list, last message is a voice message", "🎤 Voice message");
    if (type == QLatin1String("audio"))
        return i18nc("chat list, last message is an audio file", "🎵 Audio");
    return i18nc("chat list, last message is a file", "📎 File");
}

// ---- phone book

void SigmoApi::setAddressBook(QObject *book)
{
    if (m_addressBook == book)
        return;
    if (m_addressBook)
        disconnect(m_addressBook, nullptr, this, nullptr);
    m_addressBook = book;
    if (book) {
        if (book->metaObject()->indexOfSignal("changed()") >= 0)
            connect(book, SIGNAL(changed()), this, SLOT(onPhoneBookChanged()));
        if (book->metaObject()->indexOfSignal("enabledChanged(bool)") >= 0)
            connect(book, SIGNAL(enabledChanged(bool)), this, SLOT(onPhoneBookChanged()));
        connect(book, &QObject::destroyed, this, &SigmoApi::onPhoneBookChanged);
    }
    onPhoneBookChanged();
}

void SigmoApi::onPhoneBookChanged()
{
    ++m_phoneBookGeneration;
    Q_EMIT phoneBookChanged();
}

bool SigmoApi::phoneBookActive() const
{
    return m_addressBook && m_addressBook->property("enabled").toBool();
}

QVariantList SigmoApi::phoneBookEntries() const
{
    QVariantList list;
    if (phoneBookActive())
        QMetaObject::invokeMethod(m_addressBook.data(), "entryList", Qt::DirectConnection, Q_RETURN_ARG(QVariantList, list));
    return list;
}

QString SigmoApi::phoneBookName(const QString &e164) const
{
    QString name;
    if (!e164.isEmpty() && phoneBookActive())
        QMetaObject::invokeMethod(m_addressBook.data(), "nameFor", Qt::DirectConnection, Q_RETURN_ARG(QString, name),
                                  Q_ARG(QString, e164));
    return name;
}

QString SigmoApi::phoneBookPhoto(const QString &e164) const
{
    bool has = false;
    if (!e164.isEmpty() && phoneBookActive())
        QMetaObject::invokeMethod(m_addressBook.data(), "hasPhoto", Qt::DirectConnection, Q_RETURN_ARG(bool, has),
                                  Q_ARG(QString, e164));
    if (!has)
        return {};
    return QStringLiteral("image://sigmo-phonebook/%1/%2").arg(e164).arg(m_phoneBookGeneration);
}

QImage SigmoApi::phoneBookImage(const QString &e164) const
{
    QImage image;
    if (!e164.isEmpty() && phoneBookActive())
        QMetaObject::invokeMethod(m_addressBook.data(), "photoImage", Qt::DirectConnection, Q_RETURN_ARG(QImage, image),
                                  Q_ARG(QString, e164));
    return image;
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
    QString n = number;
    n.remove(QRegularExpression(QStringLiteral("[^0-9+]")));
    if (n.startsWith(QLatin1Char('+')))
        return n;
    if (n.startsWith(QLatin1String("00")))
        return QLatin1Char('+') + n.mid(2);
    while (n.startsWith(QLatin1Char('0')))
        n.remove(0, 1);
    QString cc = countryCode.trimmed();
    if (!cc.startsWith(QLatin1Char('+')))
        cc.prepend(QLatin1Char('+'));
    return cc + n;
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

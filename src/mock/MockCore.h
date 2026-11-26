// SPDX-License-Identifier: AGPL-3.0-or-later
#pragma once

#include "bridge/CoreBackend.h"

#include <QHash>
#include <QJsonArray>
#include <QList>
#include <QTemporaryDir>

class QTimer;

// In-memory CoreBackend with realistic sample data: chats, groups, quotes, reactions, edits, deletions,
// image attachments, unread counts. Executes every command locally and answers with the events the real core
// would send. Optionally simulates incoming messages and typing.
//
// Onboarding: start with StartState::Unregistered. register_primary without captcha asks for one; any captcha
// works; confirm_code accepts any code, a code starting with "9" asks for the PIN first. link_secondary shows a
// provisioning URL and completes after linkDelayMs.
class MockCore : public CoreBackend
{
    Q_OBJECT
public:
    enum class StartState { Registered, Unregistered };

    explicit MockCore(StartState start = StartState::Registered, QObject *parent = nullptr);
    ~MockCore() override;

    qint64 command(const QJsonObject &cmd) override;
    QJsonValue query(const QJsonObject &q) override;
    bool shutdown() override;

    // Incoming messages and typing every few seconds (off by default for stable screenshots).
    void setSimulation(bool enabled);
    void setLinkDelay(int ms) { m_linkDelayMs = ms; }
    // Emits call_incoming for the given thread (placeholder flow).
    void simulateIncomingCall(const QString &thread, bool video);
    // Emits typing started for the thread by its first other member (until a message or timeout).
    void simulateTyping(const QString &thread);
    QString selfAci() const { return m_selfAci; }
    // Holds sending behind a captcha challenge (captcha_required scope "send") until submit_captcha.
    void simulateSendCaptcha();
    // Answer the "search" query like the core (default) or with null like cores without search.
    void setSearchAvailable(bool available) { m_searchAvailable = available; }

private:
    struct Contact {
        QString aci, given, family, number, username, avatar;
        bool blocked = false;
        bool verified = false;
        QString name() const { return QString(given + QLatin1Char(' ') + family).trimmed(); }
    };

    void populate();
    QString addContact(const QString &key, const QString &given, const QString &family, const QString &number,
                       const QString &avatar = {}, const QString &username = {});
    QJsonObject &addThread(const QString &id, const QString &kind, const QString &title, const QString &avatar = {});
    QJsonObject &addMessage(const QString &thread, const QString &author, qint64 ts, const QString &body);
    QJsonObject &addSystem(const QString &thread, qint64 ts, const QString &body, const QString &author = {});
    QJsonObject imageAttachment(const QString &file, const QString &thumb, int w, int h);
    void react(QJsonObject &msg, const QString &emoji, const QStringList &authorAcis);
    void quote(QJsonObject &msg, const QJsonObject &target);
    void finishThreads();

    QString nameOf(const QString &aci) const;
    QJsonObject contactJson(const Contact &c) const;
    QJsonObject *findMessage(const QString &thread, const QString &author, qint64 ts);
    QJsonObject *findMessageById(qint64 id);
    void refreshThread(const QString &thread, bool emitEvent = true);
    void emitThread(const QString &thread);
    void emitUnreadTotal();
    int unreadTotal() const;
    int expireTimerOf(const QString &thread) const;
    QJsonArray search(const QJsonObject &q) const;
    void emitLater(int ms, const QString &type, const QJsonObject &payload);
    void emitNow(const QString &type, QJsonObject payload);
    void finish(qint64 id, bool ok, const QString &error = {}, const QJsonObject &data = {});
    void setStatusLater(const QString &thread, qint64 id, const QString &status, int ms);
    void receive(const QString &thread, const QString &author, const QString &body);
    void simulateStep();
    QJsonObject account() const;
    QJsonObject profileJson() const;
    QJsonObject groupJson(const QString &group) const;
    void groupSystem(const QString &group, const QString &code);

    StartState m_state;
    QString m_accountState;
    QTemporaryDir m_dir;
    QString m_selfAci;
    QString m_selfNumber = QStringLiteral("+4915100000000");
    bool m_primary = true;
    QString m_given = QStringLiteral("Alex");
    QString m_family = QStringLiteral("Berger");
    QString m_about = QStringLiteral("Unterwegs mit dem Rad");
    QString m_avatar;
    QString m_username = QStringLiteral("alex.07");
    QString m_pendingPhone;
    bool m_pinAsked = false;

    QHash<QString, Contact> m_contacts; // by aci
    QHash<QString, QString> m_keys;     // short key -> aci
    QHash<QString, QJsonObject> m_threads;
    QHash<QString, QList<QJsonObject>> m_messages; // oldest first
    struct Group {
        QString description, inviteLink;
        QList<QPair<QString, QString>> members; // aci, role
        QStringList pending;
    };
    QHash<QString, Group> m_groups;
    QJsonArray m_devices;
    QJsonObject m_options{{QStringLiteral("read_receipts"), true}, {QStringLiteral("typing_indicators"), true},
                          {QStringLiteral("link_previews"), false}};
    QString m_captchaToken;

    qint64 m_nextId = 1;
    qint64 m_nextCommand = 1;
    int m_linkDelayMs = 8000;
    int m_simStep = 0;
    QTimer *m_simTimer = nullptr;
    bool m_searchAvailable = true;
};

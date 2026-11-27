// SPDX-License-Identifier: AGPL-3.0-or-later
#include "DemoSession.h"

#include "DemoPhoneBook.h"
#include "MockCore.h"
#include "app/UiSettings.h"
#include "models/SigmoApi.h"
#include "models/SigmoModels.h"
#include "platform/AddressBook.h"
#include "platform/ContactDirectory.h"
#include "platform/Settings.h"

#include <KSharedConfig>
#include <QAbstractItemModel>
#include <QJsonArray>
#include <QUrl>

using namespace Qt::StringLiterals;

DemoSession::DemoSession(const Options &options, QObject *parent)
    : QObject(parent)
    , m_core(new MockCore(options.registered ? MockCore::StartState::Registered : MockCore::StartState::Unregistered, this))
    , m_settings(new Settings(KSharedConfig::openConfig(m_dir.filePath(u"sigmorc"_s), KConfig::SimpleConfig), this))
    , m_phoneBook(DemoPhoneBook::create(m_dir.filePath(u"phonebook"_s), this))
{
    m_settings->setAutostartDirectory(m_dir.filePath(u"autostart"_s));
    m_core->setLinkDelay(options.linkDelayMs);
    m_core->setSimulation(options.simulate);
}

DemoSession::~DemoSession()
{
    m_core->shutdown();
}

CoreBackend *DemoSession::core() const
{
    return m_core;
}

QString DemoSession::filePath(const QString &name) const
{
    return m_dir.filePath(name);
}

SigmoApi *DemoSession::setUpModels()
{
    if (m_contacts) {
        return SigmoModels::api();
    }
    m_addressBook = new AddressBook(this);
    m_addressBook->setSourceModel(m_phoneBook);
    m_contacts = new ContactDirectory(m_core, m_addressBook, this);
    m_contacts->followSettings(m_settings);
    SigmoApi *api = SigmoModels::initialize(m_core, m_contacts);
    m_uiSettings = new UiSettings(m_settings, api, this);
    api->setSettings(m_uiSettings);
    api->setUiSettingsLocation(QUrl::fromLocalFile(m_dir.filePath(u"ui.conf"_s)));
    return api;
}

QString DemoSession::threadByTitle(const QString &title) const
{
    const QJsonArray threads = m_core->query({{u"q"_s, u"threads"_s}}).toArray();
    for (const auto &t : threads) {
        const QJsonObject o = t.toObject();
        if (o.value(u"title").toString().startsWith(title, Qt::CaseInsensitive)) {
            return o.value(u"id").toString();
        }
    }
    return {};
}

void DemoSession::typing(const QString &thread)
{
    demoCommand(u"typing"_s, thread);
}

void DemoSession::incomingCall(const QString &thread, bool video)
{
    demoCommand(u"call"_s, thread, video);
}

void DemoSession::sendCaptcha()
{
    demoCommand(u"send_captcha"_s);
}

void DemoSession::demoCommand(const QString &action, const QString &thread, bool video)
{
    QJsonObject cmd{{u"cmd"_s, u"demo"_s}, {u"action"_s, action}};
    if (!thread.isEmpty()) {
        cmd.insert(u"thread"_s, thread);
    }
    if (video) {
        cmd.insert(u"video"_s, true);
    }
    m_core->command(cmd);
}

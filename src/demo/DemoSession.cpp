// SPDX-License-Identifier: AGPL-3.0-or-later
#include "DemoSession.h"

#include "DemoPhoneBook.h"
#include "app/UiSettings.h"
#include "bridge/RustCore.h"
#include "log/LogCategories.h"
#include "models/SigmoApi.h"
#include "models/SigmoModels.h"
#include "platform/AddressBook.h"
#include "platform/ContactDirectory.h"
#include "platform/Settings.h"

#include <KSharedConfig>
#include <QAbstractItemModel>
#include <QDir>
#include <QJsonArray>
#include <QUrl>

using namespace Qt::StringLiterals;

DemoSession::DemoSession(const Options &options, QObject *parent)
    : QObject(parent)
    , m_core(new RustCore(this))
    , m_settings(new Settings(KSharedConfig::openConfig(m_dir.filePath(u"sigmorc"_s), KConfig::SimpleConfig), this))
    , m_phoneBook(DemoPhoneBook::create(this))
{
    m_settings->setAutostartDirectory(m_dir.filePath(u"autostart"_s));
    const QString coreDir = m_dir.filePath(u"core"_s);
    QDir().mkpath(coreDir);
    const QString error = m_core->startDemo(coreDir,
                                            {{u"state"_s, options.registered ? u"registered"_s : u"unregistered"_s},
                                             {u"link_delay_ms"_s, options.linkDelayMs},
                                             {u"simulate"_s, options.simulate}});
    if (!error.isEmpty()) {
        qCCritical(lcBoot) << "demo core did not start:" << error;
    }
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
    // Connected whenever there is an account, also after registering or linking in the session.
    const auto connectCore = [this] {
        m_core->command({{u"cmd"_s, u"connect"_s}, {u"mode"_s, u"persistent"_s}});
    };
    connect(m_core, &CoreBackend::event, this, [connectCore](const QString &type, const QJsonObject &payload) {
        if (type == "account_state"_L1 && payload.value(u"state").toString() == "registered"_L1) {
            connectCore();
        }
    });
    if (m_core->query({{u"q"_s, u"account"_s}}).toObject().value(u"state").toString() == "registered"_L1) {
        connectCore();
    }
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
    demoCommand(u"call"_s, thread, {{u"video"_s, video}});
}

void DemoSession::endCall()
{
    demoCommand(u"call_end"_s);
}

void DemoSession::groupCall(const QString &thread, bool ring)
{
    demoCommand(u"group_call"_s, thread, {{u"ring"_s, ring}});
}

void DemoSession::endGroupCall(const QString &thread)
{
    demoCommand(u"group_call_end"_s, thread);
}

void DemoSession::sendCaptcha()
{
    demoCommand(u"send_captcha"_s);
}

void DemoSession::unlink()
{
    demoCommand(u"unlink"_s);
}

void DemoSession::demoCommand(const QString &action, const QString &thread, QJsonObject fields)
{
    fields.insert(u"cmd"_s, u"demo"_s);
    fields.insert(u"action"_s, action);
    if (!thread.isEmpty()) {
        fields.insert(u"thread"_s, thread);
    }
    m_core->command(fields);
}

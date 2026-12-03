// SPDX-License-Identifier: AGPL-3.0-or-later
#include "SigmoModels.h"

#include "CallLogModel.h"
#include "CallParticipantModel.h"
#include "CallSession.h"
#include "ContactModel.h"
#include "GroupMemberModel.h"
#include "MessageModel.h"
#include "MessageSearchModel.h"
#include "NavigationTiming.h"
#include "PhoneBookImageProvider.h"
#include "PhoneBookModel.h"
#include "SigmoApi.h"
#include "ThreadListModel.h"
#include "TouchInput.h"
#include "VoiceRecorder.h"

#include <QQmlEngine>

namespace SigmoModels
{
SigmoApi *initialize(CoreBackend *core, ContactDirectory *contacts)
{
    auto *instance = SigmoApi::instance();
    if (!instance) {
        instance = new SigmoApi(core, contacts);
        constexpr const char *uri = "org.sigmo.models";
        // Not qmlRegisterSingletonInstance: that binds the instance to the first engine, and the app releases
        // its engine in the background and builds a new one later. Every engine gets the same object; C++
        // ownership keeps an engine from deleting it when it goes away.
        qmlRegisterSingletonType<SigmoApi>(uri, 1, 0, "Sigmo", [](QQmlEngine *, QJSEngine *) -> QObject * {
            SigmoApi *api = SigmoApi::instance();
            QJSEngine::setObjectOwnership(api, QJSEngine::CppOwnership);
            return api;
        });
        qmlRegisterType<ThreadListModel>(uri, 1, 0, "ThreadListModel");
        qmlRegisterType<MessageModel>(uri, 1, 0, "MessageModel");
        qmlRegisterType<MessageSearchModel>(uri, 1, 0, "MessageSearchModel");
        qmlRegisterType<ContactModel>(uri, 1, 0, "ContactModel");
        qmlRegisterType<GroupMemberModel>(uri, 1, 0, "GroupMemberModel");
        qmlRegisterType<PhoneBookModel>(uri, 1, 0, "PhoneBookModel");
        qmlRegisterType<NavigationTiming>(uri, 1, 0, "NavigationTiming");
        qmlRegisterType<VoiceRecorder>(uri, 1, 0, "VoiceRecorder");
        qmlRegisterType<CallLogModel>(uri, 1, 0, "CallLogModel");
        qmlRegisterUncreatableType<CallSession>(uri, 1, 0, "CallSession", QStringLiteral("Sigmo.call is the only one"));
        qmlRegisterUncreatableType<CallParticipantModel>(uri, 1, 0, "CallParticipantModel", QStringLiteral("Sigmo.call.participants"));
        TouchInput::install();
    }
    return instance;
}

SigmoApi *api()
{
    return SigmoApi::instance();
}

void registerImageProviders(QQmlEngine *engine)
{
    if (engine && !engine->imageProvider(QString::fromLatin1(PhoneBookImageProvider::Id)))
        engine->addImageProvider(QString::fromLatin1(PhoneBookImageProvider::Id), new PhoneBookImageProvider);
}

void ensureImageProviders(QObject *qmlObject)
{
    registerImageProviders(qmlEngine(qmlObject));
}
}

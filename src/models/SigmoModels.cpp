// SPDX-License-Identifier: AGPL-3.0-or-later
#include "SigmoModels.h"

#include "ContactModel.h"
#include "GroupMemberModel.h"
#include "MessageModel.h"
#include "SigmoApi.h"
#include "ThreadListModel.h"

#include <QQmlEngine>

namespace SigmoModels
{
SigmoApi *initialize(CoreBackend *core, QObject *settings)
{
    auto *instance = SigmoApi::instance();
    if (!instance) {
        instance = new SigmoApi(core);
        constexpr const char *uri = "org.sigmo.models";
        qmlRegisterSingletonInstance(uri, 1, 0, "Sigmo", instance);
        qmlRegisterType<ThreadListModel>(uri, 1, 0, "ThreadListModel");
        qmlRegisterType<MessageModel>(uri, 1, 0, "MessageModel");
        qmlRegisterType<ContactModel>(uri, 1, 0, "ContactModel");
        qmlRegisterType<GroupMemberModel>(uri, 1, 0, "GroupMemberModel");
    }
    if (settings)
        instance->setSettings(settings);
    return instance;
}

SigmoApi *api()
{
    return SigmoApi::instance();
}
}

# SPDX-License-Identifier: AGPL-3.0-or-later
# QML module org.sigmo.ui (static library). Consumers link sigmo_qmlplugin, add
# Q_IMPORT_QML_PLUGIN(org_sigmo_uiPlugin) and load engine.loadFromModule("org.sigmo.ui", "Main").
# The C++ side (module org.sigmo.models) must be registered first via SigmoModels::initialize().
set_source_files_properties(components/Style.qml components/SyncText.qml PROPERTIES QT_QML_SINGLETON_TYPE TRUE)
# Imported by path ("../js/Emoji.js"), not as a module type; no qmldir entry.
set_source_files_properties(js/Emoji.js PROPERTIES QT_QML_SKIP_QMLDIR_ENTRY TRUE)
set_source_files_properties(${CMAKE_SOURCE_DIR}/data/icons/org.sigmo.Sigmo.svg PROPERTIES QT_RESOURCE_ALIAS images/sigmo.svg)

qt_add_library(sigmo_qml STATIC)
qt_add_qml_module(sigmo_qml
    URI org.sigmo.ui
    VERSION 1.0
    QML_FILES
        Main.qml
        components/ActionSheet.qml
        components/AudioAttachment.qml
        components/AvatarPicker.qml
        components/BusyBar.qml
        components/CallBar.qml
        components/CallButton.qml
        components/CallTile.qml
        components/Composer.qml
        components/ContactsPlaceholder.qml
        components/ContactDelegate.qml
        components/EmojiPicker.qml
        components/FloatingActionButton.qml
        components/GroupCallBar.qml
        components/LazyPopup.qml
        components/MessageDelegate.qml
        components/MessageFocus.qml
        components/MuteSheet.qml
        components/PendingCommand.qml
        components/PollDialog.qml
        components/PollView.qml
        components/ScheduleDialog.qml
        components/ScheduledBar.qml
        components/SettingComboBox.qml
        components/SettingSwitch.qml
        components/StatusTicks.qml
        components/StayAtTop.qml
        components/StickerPicker.qml
        components/Style.qml
        components/SyncText.qml
        components/SystemBack.qml
        components/ThreadAvatar.qml
        components/ThreadDelegate.qml
        components/TypingDots.qml
        components/UnreadBadge.qml
        components/VoiceRecordButton.qml
        js/Emoji.js
        pages/CallLogPage.qml
        pages/CallPage.qml
        pages/ChatDetailsPage.qml
        pages/ChatListPage.qml
        pages/ChatPage.qml
        pages/GroupMembersPage.qml
        pages/ImageViewerPage.qml
        pages/JoinGroupPage.qml
        pages/LinkDevicePage.qml
        pages/LinkedDevicesPage.qml
        pages/NewChatPage.qml
        pages/NewGroupPage.qml
        pages/ProfilePage.qml
        pages/RegisterPage.qml
        pages/SafetyNumberPage.qml
        pages/SettingsPage.qml
        pages/StartPage.qml
        pages/WelcomePage.qml
    RESOURCES
        ${CMAKE_SOURCE_DIR}/data/icons/org.sigmo.Sigmo.svg
)

# German (and later other) translations: po/<lang>/sigmo.po
if(EXISTS ${CMAKE_CURRENT_SOURCE_DIR}/po)
    ki18n_install(po)
endif()

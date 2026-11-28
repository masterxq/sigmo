# SPDX-License-Identifier: AGPL-3.0-or-later
# sigmo-ui-preview: the real QML in the demo mode (DemoSession), for screenshots (QT_QPA_PLATFORM=offscreen) and manual UI work.
add_executable(sigmo-ui-preview preview.cpp)
target_link_libraries(sigmo-ui-preview PRIVATE
    sigmo_demo sigmo_models sigmo_platform sigmo_qmlplugin
    Qt6::Quick Qt6::QuickControls2 KF6::I18n KF6::I18nQml)
target_compile_definitions(sigmo-ui-preview PRIVATE
    SIGMO_PREVIEW_LOCALE_DIR="${CMAKE_CURRENT_BINARY_DIR}/locale")

# Compile the German catalog for the preview (installed translations come from qml/po via ki18n_install).
find_program(MSGFMT_EXECUTABLE msgfmt)
if(MSGFMT_EXECUTABLE AND EXISTS ${CMAKE_SOURCE_DIR}/qml/po/de/sigmo.po)
    set(_mo ${CMAKE_CURRENT_BINARY_DIR}/locale/de/LC_MESSAGES/sigmo.mo)
    add_custom_command(OUTPUT ${_mo}
        COMMAND ${CMAKE_COMMAND} -E make_directory ${CMAKE_CURRENT_BINARY_DIR}/locale/de/LC_MESSAGES
        COMMAND ${MSGFMT_EXECUTABLE} -o ${_mo} ${CMAKE_SOURCE_DIR}/qml/po/de/sigmo.po
        DEPENDS ${CMAKE_SOURCE_DIR}/qml/po/de/sigmo.po)
    add_custom_target(sigmo-ui-preview-mo ALL DEPENDS ${_mo})
    add_dependencies(sigmo-ui-preview sigmo-ui-preview-mo)
endif()

# Loads every page once offscreen and fails on QML warnings.
add_test(NAME ui-smoke COMMAND sigmo-ui-preview --check)
set_tests_properties(ui-smoke PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen;QT_QUICK_CONTROLS_MOBILE=1" TIMEOUT 120)

add_executable(tst_models tst_models.cpp)
target_link_libraries(tst_models PRIVATE sigmo_demo sigmo_models sigmo_platform Qt6::Test Qt6::Gui)
add_test(NAME ui-models COMMAND tst_models)
set_tests_properties(ui-models PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen")

# Touch input on the real pages: a tap opens a chat without a menu, long press and right click open it.
add_executable(tst_touch tst_touch.cpp)
target_link_libraries(tst_touch PRIVATE
    sigmo_demo sigmo_models sigmo_platform sigmo_qmlplugin
    Qt6::Quick Qt6::QuickControls2 Qt6::Test KF6::I18n KF6::I18nQml)
add_test(NAME ui-touch COMMAND tst_touch)
set_tests_properties(ui-touch PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen;QT_QUICK_CONTROLS_MOBILE=1" TIMEOUT 120)

# Voice messages by touch: hold, slide to cancel, tap. A generated tone stands in for the microphone; the audio
# servers of the session are out of reach.
add_executable(tst_voice tst_voice.cpp)
target_link_libraries(tst_voice PRIVATE
    sigmo_demo sigmo_models sigmo_platform sigmo_qmlplugin
    Qt6::Quick Qt6::QuickControls2 Qt6::Test KF6::I18n KF6::I18nQml)
add_test(NAME ui-voice COMMAND tst_voice)
set_tests_properties(ui-voice PROPERTIES ENVIRONMENT
    "QT_QPA_PLATFORM=offscreen;QT_QUICK_CONTROLS_MOBILE=1;SIGMO_VOICE_SOURCE=tone;PULSE_SERVER=unix:/nonexistent;PIPEWIRE_REMOTE=nonexistent"
    TIMEOUT 120)

# The onboarding pages (welcome, registration, linking) without an account.
add_test(NAME ui-smoke-onboarding COMMAND sigmo-ui-preview --check --unregistered)
set_tests_properties(ui-smoke-onboarding PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen;QT_QUICK_CONTROLS_MOBILE=1" TIMEOUT 120)

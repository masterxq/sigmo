# SPDX-License-Identifier: AGPL-3.0-or-later
# Tests for src/app: process life cycle of the sigmo executable on a private session bus.
find_program(DBUS_RUN_SESSION dbus-run-session)
find_program(GDBUS gdbus)
if(DBUS_RUN_SESSION AND GDBUS)
    add_test(NAME app-dbus-activation
             COMMAND /bin/sh ${CMAKE_CURRENT_SOURCE_DIR}/dbus_activation.sh $<TARGET_FILE:sigmo>
                     ${CMAKE_CURRENT_BINARY_DIR}/dbus-activation)
    set_tests_properties(app-dbus-activation PROPERTIES TIMEOUT 120)
endif()

# Window life cycle with the real QML on sample data.
add_executable(test_application test_application.cpp)
target_include_directories(test_application PRIVATE ${PROJECT_SOURCE_DIR}/src/app)
target_link_libraries(test_application PRIVATE
    sigmo_app sigmo_models sigmo_mock sigmo_qmlplugin
    Qt6::Test Qt6::Widgets Qt6::Quick KF6::I18n KF6::I18nQml)
add_test(NAME app-application COMMAND test_application)
set_tests_properties(app-application PROPERTIES
    ENVIRONMENT "QT_QPA_PLATFORM=offscreen;QT_QUICK_CONTROLS_MOBILE=1;QT_LOGGING_RULES=sigmo.*.debug=false"
    TIMEOUT 120)

# Start of the core: key file, key and database errors, starting over.
add_executable(test_coreboot test_coreboot.cpp)
target_include_directories(test_coreboot PRIVATE ${PROJECT_SOURCE_DIR}/src/app)
target_link_libraries(test_coreboot PRIVATE sigmo_app Qt6::Test)
add_test(NAME app-coreboot COMMAND test_coreboot)
set_tests_properties(app-coreboot PROPERTIES ENVIRONMENT "QT_LOGGING_RULES=sigmo.*.debug=false" TIMEOUT 60)

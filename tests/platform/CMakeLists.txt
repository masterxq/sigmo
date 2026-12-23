# SPDX-License-Identifier: AGPL-3.0-or-later
# Tests for src/sync and src/platform. Nothing here talks to the user's session: D-Bus tests run under
# dbus-run-session with fake services, everything else uses fakes.
include(ECMAddTests)

# Fakes (FakeCore and friends) on top of the core interface.
add_library(sigmo_test_corebackend STATIC Fakes.h)
set_target_properties(sigmo_test_corebackend PROPERTIES LINKER_LANGUAGE CXX)
target_link_libraries(sigmo_test_corebackend PUBLIC sigmo_common sigmo_backend sigmo_sync Qt6::Core)
target_include_directories(sigmo_test_corebackend INTERFACE ${CMAKE_CURRENT_SOURCE_DIR})

# Keep tests away from the user's configuration; notifyrc is found through XDG_DATA_DIRS.
set(_xdg ${CMAKE_CURRENT_BINARY_DIR}/xdg)
configure_file(${PROJECT_SOURCE_DIR}/data/sigmo.notifyrc ${_xdg}/data/knotifications6/sigmo.notifyrc COPYONLY)
file(MAKE_DIRECTORY ${_xdg}/config ${_xdg}/cache ${_xdg}/home)
# The ringtone of a call notification must not reach the audio devices of the session: notification sounds off, and
# no sound server or sound driver to reach either.
file(WRITE ${_xdg}/config/kdeglobals "[Sounds]\nEnable=false\n")
set(_env
    PULSE_SERVER=unix:/nonexistent
    PIPEWIRE_REMOTE=nonexistent
    CANBERRA_DRIVER=null
    QT_QPA_PLATFORM=offscreen
    "QT_LOGGING_RULES=sigmo.*.debug=false"
    XDG_CONFIG_HOME=${_xdg}/config
    XDG_DATA_HOME=${_xdg}/home
    XDG_CACHE_HOME=${_xdg}/cache
    XDG_DATA_DIRS=${_xdg}/data:/usr/local/share:/usr/share
)

ecm_add_tests(
    test_syncscheduler.cpp
    test_backoff.cpp
    test_clockjump.cpp
    LINK_LIBRARIES sigmo_sync sigmo_platform sigmo_test_corebackend Qt6::Test
    NAME_PREFIX "platform-"
)

ecm_add_test(test_platformutils.cpp
    TEST_NAME test_platformutils
    NAME_PREFIX "platform-"
    LINK_LIBRARIES sigmo_platform sigmo_test_corebackend Qt6::Test Qt6::Gui KF6::ConfigCore
)

foreach(_t test_syncscheduler test_backoff test_clockjump test_platformutils)
    set_tests_properties(platform-${_t} PROPERTIES ENVIRONMENT "${_env}")
endforeach()

# D-Bus based tests need a private bus; skipped when dbus-run-session is missing.
find_program(DBUS_RUN_SESSION dbus-run-session)
add_executable(test_platformdbus test_platformdbus.cpp)
target_link_libraries(test_platformdbus sigmo_platform sigmo_test_corebackend Qt6::Test Qt6::DBus Qt6::Widgets
                      KF6::Notifications KF6::StatusNotifierItem)
if(DBUS_RUN_SESSION)
    add_test(NAME platform-test_platformdbus COMMAND ${DBUS_RUN_SESSION} -- $<TARGET_FILE:test_platformdbus>)
    set_tests_properties(platform-test_platformdbus PROPERTIES ENVIRONMENT "${_env};SIGMO_PRIVATE_BUS=1")
endif()

# Manual probe against the real PowerDevil of the running session (schedules a wakeup ~15 s ahead, waits for the
# callback, clears it). Not part of ctest; run with SIGMO_POWERDEVIL_PROBE=1.
add_executable(probe_powerdevil probe_powerdevil.cpp)
target_link_libraries(probe_powerdevil sigmo_platform sigmo_test_corebackend Qt6::DBus)

# Timing of the phone book with thousands of entries, for a build with optimization. Not part of ctest.
add_executable(bench_addressbook bench_addressbook.cpp)
target_link_libraries(bench_addressbook sigmo_models sigmo_platform sigmo_test_corebackend Qt6::Test Qt6::Gui)

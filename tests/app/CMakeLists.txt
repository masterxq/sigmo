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

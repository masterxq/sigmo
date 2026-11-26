# SPDX-License-Identifier: AGPL-3.0-or-later
find_package(Qt6Keychain REQUIRED)

add_library(sigmo_bridge STATIC
    CoreBackend.h
    DatabaseKey.cpp DatabaseKey.h
)
target_link_libraries(sigmo_bridge PUBLIC sigmo_common Qt6::Core PRIVATE qt6keychain)

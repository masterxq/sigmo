# SPDX-License-Identifier: AGPL-3.0-or-later
find_package(PkgConfig REQUIRED)
pkg_check_modules(LIBSECRET REQUIRED IMPORTED_TARGET libsecret-1)

# The core interface alone (command tracking, logging): what platform services and models need.
add_library(sigmo_backend STATIC CoreBackend.cpp CoreBackend.h)
target_link_libraries(sigmo_backend PUBLIC sigmo_common Qt6::Core)

add_library(sigmo_bridge STATIC
    DatabaseKey.cpp DatabaseKey.h
)
target_link_libraries(sigmo_bridge PUBLIC sigmo_common sigmo_backend Qt6::Core PRIVATE Qt6::DBus PkgConfig::LIBSECRET KF6::I18n)
target_compile_definitions(sigmo_bridge PRIVATE TRANSLATION_DOMAIN="sigmo")

if(SIGMO_WITH_RUST_CORE)
    target_sources(sigmo_bridge PRIVATE RustCore.cpp RustCore.h)
    target_link_libraries(sigmo_bridge PUBLIC sigmo_core)
    target_compile_definitions(sigmo_bridge PUBLIC SIGMO_WITH_RUST_CORE)
endif()

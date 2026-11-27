# SPDX-License-Identifier: AGPL-3.0-or-later
# Rust core. Provides the C++ target `sigmo_core`:
#   #include "sigmo_core/lib.h"      (generated cxx bridge, namespace sigmo::ffi)
#   #include "sigmo/event_sink.h"    (abstract EventSink to implement in C++)
# Cargo builds into the CMake build directory (Corrosion chooses the target dir).

# Crates with local fixes (core/patches): fetched and patched into core/third_party before cargo sees them.
execute_process(COMMAND ${CMAKE_CURRENT_SOURCE_DIR}/patches/prepare.sh RESULT_VARIABLE _sigmo_prepare)
if(NOT _sigmo_prepare EQUAL 0)
    message(FATAL_ERROR "core/patches/prepare.sh failed")
endif()

corrosion_import_crate(MANIFEST_PATH ${CMAKE_CURRENT_SOURCE_DIR}/Cargo.toml CRATES sigmo-ffi LOCKED)

# libsignal's build scripts need protoc; keep the configure-time value for builds started from an IDE.
if(DEFINED ENV{PROTOC})
    corrosion_set_env_vars(sigmo_ffi "PROTOC=$ENV{PROTOC}")
endif()
# Compiler cache (top-level CMakeLists.txt), likewise kept for builds started without the environment.
if(SIGMO_SCCACHE)
    corrosion_set_env_vars(sigmo_ffi "RUSTC_WRAPPER=${SIGMO_SCCACHE}" "SCCACHE_DIR=$ENV{SCCACHE_DIR}")
endif()

corrosion_add_cxxbridge(sigmo_core CRATE sigmo_ffi FILES lib.rs)
target_include_directories(sigmo_core PUBLIC ${CMAKE_CURRENT_SOURCE_DIR}/sigmo-ffi/include)
target_compile_features(sigmo_core PUBLIC cxx_std_17)
# The bridge reports errors as C++ exceptions (rust::Error); KDECompilerSettings disables them by default.
# Code calling sigmo_core_start() needs them as well.
if(COMMAND kde_target_enable_exceptions)
    kde_target_enable_exceptions(sigmo_core PUBLIC)
else()
    target_compile_options(sigmo_core PUBLIC -fexceptions)
endif()
find_package(Threads REQUIRED)
target_link_libraries(sigmo_core PUBLIC Threads::Threads ${CMAKE_DL_LIBS} m)

if(BUILD_TESTING)
    add_subdirectory(ffi-test)
endif()

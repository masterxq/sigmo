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

# 1:1 calls (option SIGMO_CALLS): the core loads libsigmo_calls.so at run time; without it calls are unavailable.
if(SIGMO_CALLS)
    set(_sigmo_ffi_features FEATURES calls)
endif()
corrosion_import_crate(MANIFEST_PATH ${CMAKE_CURRENT_SOURCE_DIR}/Cargo.toml CRATES sigmo-ffi LOCKED ${_sigmo_ffi_features})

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

# Calling library (sigmo-calls/include/sigmo_calls.h) for the C++ side (video frames). Code using it compiles the
# calls to the library only with SIGMO_HAVE_CALLS=1, which the target carries once the library is part of the build.
add_library(sigmo_calls INTERFACE)
target_include_directories(sigmo_calls INTERFACE ${CMAKE_CURRENT_SOURCE_DIR}/sigmo-calls/include)

if(BUILD_TESTING)
    add_subdirectory(ffi-test)
endif()

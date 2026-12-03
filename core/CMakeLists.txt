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
# A changed patch prepares its crate again at the next build (configure runs again).
file(GLOB _sigmo_patches CONFIGURE_DEPENDS ${CMAKE_CURRENT_SOURCE_DIR}/patches/*.patch)
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS ${CMAKE_CURRENT_SOURCE_DIR}/patches/prepare.sh ${_sigmo_patches})

# Calls (option SIGMO_CALLS): the core loads libsigmo_calls.so at run time; without it calls are unavailable.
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

# The core links BoringSSL (libsignal) statically, which uses OpenSSL's symbol names. A program must not export
# them: GNU ld exports symbols of the program that a linked shared library needs, and libsigmo_calls.so would then
# call BoringSSL instead of the system's OpenSSL.
target_link_options(sigmo_core INTERFACE "LINKER:--exclude-libs,libsigmo_ffi.a")

# Calling library libsigmo_calls.so (option SIGMO_CALLS of the top-level CMakeLists.txt), target sigmo_calls with
# sigmo-calls/include/sigmo_calls.h for the C++ side (video frames). Code calling into it is compiled only with
# SIGMO_HAVE_CALLS=1, which the target carries when the library is built.
if(SIGMO_CALLS)
    add_subdirectory(webrtc)
    corrosion_import_crate(MANIFEST_PATH ${CMAKE_CURRENT_SOURCE_DIR}/Cargo.toml CRATES sigmo-calls LOCKED)
    # RingRTC's build script links libwebrtc.a of core/webrtc and the system libraries it needs.
    corrosion_set_env_vars(sigmo_calls "WEBRTC_LIB_DIR=${SIGMO_WEBRTC_LIB_DIR}"
                           "WEBRTC_SYSTEM_LIBS=${SIGMO_WEBRTC_SYSTEM_LIBS}"
                           # cubeb's PulseAudio backend comes as a static library with a Rust std of its own; with
                           # cross-crate LTO (the package's release profile) std would also be part of the library's
                           # own object, and the two collide (multiple definitions). The core keeps its LTO.
                           "CARGO_PROFILE_RELEASE_LTO=false")
    if(DEFINED ENV{PROTOC})
        corrosion_set_env_vars(sigmo_calls "PROTOC=$ENV{PROTOC}")
    endif()
    if(SIGMO_SCCACHE)
        corrosion_set_env_vars(sigmo_calls "RUSTC_WRAPPER=${SIGMO_SCCACHE}" "SCCACHE_DIR=$ENV{SCCACHE_DIR}")
    endif()
    add_dependencies(_cargo-build_sigmo_calls sigmo_webrtc)
    target_compile_definitions(sigmo_calls INTERFACE SIGMO_HAVE_CALLS=1)
    install(FILES $<TARGET_FILE:sigmo_calls-shared> DESTINATION ${SIGMO_PRIVATE_LIBDIR})
else()
    add_library(sigmo_calls INTERFACE)
endif()
target_include_directories(sigmo_calls INTERFACE ${CMAKE_CURRENT_SOURCE_DIR}/sigmo-calls/include)

if(BUILD_TESTING)
    add_subdirectory(ffi-test)
    if(SIGMO_CALLS)
        add_test(NAME sigmo_calls_exports
                 COMMAND ${CMAKE_COMMAND} -DNM=${CMAKE_NM} -DLIBRARY=$<TARGET_FILE:sigmo_calls-shared>
                         -P ${CMAKE_CURRENT_SOURCE_DIR}/sigmo-calls/check-exports.cmake)
        # Two engines in one process call each other with tones (sigmo-calls-sys/tests/two_engines.rs).
        add_test(NAME sigmo_calls_two_engines
                 COMMAND ${CMAKE_COMMAND} -E env SIGMO_CALLS_LIBRARY=$<TARGET_FILE:sigmo_calls-shared>
                         "LD_LIBRARY_PATH=$ENV{LD_LIBRARY_PATH}" $<TARGET_FILE:Rust::Cargo> test --locked
                         --manifest-path ${CMAKE_CURRENT_SOURCE_DIR}/Cargo.toml -p sigmo-calls-sys --test two_engines
                         --target-dir ${CMAKE_CURRENT_BINARY_DIR}/cargo-test)
        set_tests_properties(sigmo_calls_two_engines PROPERTIES TIMEOUT 300)
    endif()
endif()

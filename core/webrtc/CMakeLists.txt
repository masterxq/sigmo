# SPDX-License-Identifier: AGPL-3.0-or-later
# Signal's WebRTC fork as RingRTC needs it (libwebrtc.a), from source with the system's toolchain: GN
# (generate-ninja), ninja, clang, libstdc++, GNU ld, and the system's OpenSSL, abseil, libvpx, libyuv and libsrtp2.
# At configure time fetch.sh fetches the sources once into SIGMO_WEBRTC_SOURCES (shared by all build directories;
# a source package carries them already) and prepare.sh makes a buildable copy here; the target sigmo_webrtc runs
# ninja on it. Results for the Rust build: SIGMO_WEBRTC_LIB_DIR and SIGMO_WEBRTC_SYSTEM_LIBS.

set(SIGMO_WEBRTC_SOURCES "${PROJECT_SOURCE_DIR}/core/third_party/webrtc" CACHE PATH
    "Sources of Signal's WebRTC fork, fetched by core/webrtc/fetch.sh unless present")
set(SIGMO_WEBRTC_JOBS "" CACHE STRING "Parallel jobs of the WebRTC build (empty: ninja's default)")

find_program(SIGMO_GN NAMES gn REQUIRED)
find_program(SIGMO_NINJA NAMES ninja ninja-build REQUIRED)
find_package(Python3 REQUIRED COMPONENTS Interpreter)
find_package(PkgConfig REQUIRED)
pkg_check_modules(SIGMO_WEBRTC_DEPS REQUIRED absl_base vpx libsrtp2 openssl)

# clang of the system: GN wants its prefix and major version (for the resource directory)
find_program(SIGMO_WEBRTC_CLANG NAMES clang REQUIRED)
file(REAL_PATH "${SIGMO_WEBRTC_CLANG}" _clang)
cmake_path(GET _clang PARENT_PATH _clang_bin)
cmake_path(GET _clang_bin PARENT_PATH SIGMO_WEBRTC_CLANG_BASE)
execute_process(COMMAND "${_clang}" -dumpversion OUTPUT_VARIABLE _clang_version OUTPUT_STRIP_TRAILING_WHITESPACE
                COMMAND_ERROR_IS_FATAL ANY)
string(REGEX MATCH "^[0-9]+" SIGMO_WEBRTC_CLANG_VERSION "${_clang_version}")

if(CMAKE_SYSTEM_PROCESSOR MATCHES "^(x86_64|AMD64)$")
    set(SIGMO_WEBRTC_CPU x64)
elseif(CMAKE_SYSTEM_PROCESSOR MATCHES "^(aarch64|arm64)$")
    set(SIGMO_WEBRTC_CPU arm64)
else()
    message(FATAL_ERROR "WebRTC: no GN target_cpu for ${CMAKE_SYSTEM_PROCESSOR}")
endif()
# Debug information (symbol_level 1: functions and lines) except in release builds
if(CMAKE_BUILD_TYPE MATCHES "^(Release|MinSizeRel)$")
    set(SIGMO_WEBRTC_SYMBOL_LEVEL 0)
else()
    set(SIGMO_WEBRTC_SYMBOL_LEVEL 1)
endif()
# Compiler cache of the top-level CMakeLists.txt
set(SIGMO_WEBRTC_CC_WRAPPER "${SIGMO_SCCACHE}")

# The WebRTC version must be the one of RingRTC.
set(_ringrtc "${PROJECT_SOURCE_DIR}/core/third_party/ringrtc")
file(STRINGS "${_ringrtc}/config/version.properties" _ringrtc_webrtc REGEX "^webrtc.version=")
file(STRINGS "${CMAKE_CURRENT_SOURCE_DIR}/sources.txt" _sources_webrtc REGEX "^# webrtc.version ")
string(REPLACE "webrtc.version=" "" _ringrtc_webrtc "${_ringrtc_webrtc}")
string(REPLACE "# webrtc.version " "" _sources_webrtc "${_sources_webrtc}")
if(NOT _ringrtc_webrtc STREQUAL _sources_webrtc)
    message(FATAL_ERROR "RingRTC wants WebRTC ${_ringrtc_webrtc}, core/webrtc/sources.txt has ${_sources_webrtc}")
endif()

execute_process(COMMAND "${CMAKE_CURRENT_SOURCE_DIR}/fetch.sh" "${SIGMO_WEBRTC_SOURCES}" COMMAND_ERROR_IS_FATAL ANY)
set(_src "${CMAKE_CURRENT_BINARY_DIR}/src")
execute_process(COMMAND "${CMAKE_CURRENT_SOURCE_DIR}/prepare.sh" "${SIGMO_WEBRTC_SOURCES}" "${_src}" "${_ringrtc}"
                COMMAND_ERROR_IS_FATAL ANY)

# GN and the ninja run below need the same pkg-config environment (GN regenerates itself when BUILD files change).
set(_env "PKG_CONFIG_PATH=$ENV{PKG_CONFIG_PATH}" "SCCACHE_DIR=$ENV{SCCACHE_DIR}")
set(_out "${_src}/out/release")
configure_file(args.gn.in "${_out}/args.gn" @ONLY)
if(NOT EXISTS "${_out}/build.ninja" OR "${_out}/args.gn" IS_NEWER_THAN "${_out}/build.ninja")
    execute_process(COMMAND ${CMAKE_COMMAND} -E env ${_env} "${SIGMO_GN}" gen "${_out}"
                    WORKING_DIRECTORY "${_src}" COMMAND_ERROR_IS_FATAL ANY)
endif()

# Libraries libwebrtc.a needs, for RingRTC's build script (WEBRTC_SYSTEM_LIBS). gn desc fails on an empty list
# ("Don't know how to display"), as lib_dirs is when pkg-config finds everything in the default paths.
function(_sigmo_gn_list what out)
    execute_process(COMMAND ${CMAKE_COMMAND} -E env ${_env} "${SIGMO_GN}" desc "${_out}" //:webrtc ${what}
                    OUTPUT_VARIABLE _v ERROR_VARIABLE _e RESULT_VARIABLE _r WORKING_DIRECTORY "${_src}")
    if(NOT _r EQUAL 0)
        if(NOT _v MATCHES "Don't know how to display")
            message(FATAL_ERROR "gn desc //:webrtc ${what} failed: ${_v}${_e}")
        endif()
        set(_v "")
    endif()
    set(${out} "${_v}" PARENT_SCOPE)
endfunction()
_sigmo_gn_list(lib_dirs _dirs)
_sigmo_gn_list(libs _libs)
string(STRIP "${_dirs}" _dirs)
string(STRIP "${_libs}" _libs)
string(REPLACE "\n" ";" _dirs "${_dirs}")
string(REPLACE "\n" ";" _libs "${_libs}")
list(TRANSFORM _dirs PREPEND "-L")
list(TRANSFORM _libs PREPEND "-l")
list(JOIN _dirs " " _dirs)
list(JOIN _libs " " _libs)
set(SIGMO_WEBRTC_SYSTEM_LIBS "${_dirs} ${_libs}" PARENT_SCOPE)
set(SIGMO_WEBRTC_LIB_DIR "${_out}/obj" PARENT_SCOPE)

# ninja decides about rebuilding; it runs every time (a no-op takes about a second).
if(SIGMO_WEBRTC_JOBS)
    set(_jobs -j ${SIGMO_WEBRTC_JOBS})
endif()
add_custom_target(sigmo_webrtc
    COMMAND ${CMAKE_COMMAND} -E env ${_env} "${SIGMO_NINJA}" -C "${_out}" ${_jobs} webrtc
    BYPRODUCTS "${_out}/obj/libwebrtc.a"
    WORKING_DIRECTORY "${_src}"
    COMMENT "Building libwebrtc"
    USES_TERMINAL)

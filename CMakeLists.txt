# SPDX-License-Identifier: AGPL-3.0-or-later
cmake_minimum_required(VERSION 3.28)
project(sigmo VERSION 0.1.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)

# Compiler cache, used when SCCACHE_DIR names a cache directory (debian/build.sh, local development): sccache for
# the C++ here and, through core/CMakeLists.txt, for Rust and the C of crates (cc-rs wraps itself in sccache when
# RUSTC_WRAPPER is sccache). Hits need the same absolute source path from build to build.
if(DEFINED ENV{SCCACHE_DIR})
    find_program(SIGMO_SCCACHE sccache REQUIRED)
    set(CMAKE_CXX_COMPILER_LAUNCHER ${SIGMO_SCCACHE})
    message(STATUS "Compiler cache: ${SIGMO_SCCACHE}, directory $ENV{SCCACHE_DIR}")
endif()

find_package(ECM 6.0 REQUIRED NO_MODULE)
set(CMAKE_MODULE_PATH ${ECM_MODULE_PATH})
include(KDEInstallDirs)
include(KDECMakeSettings)
include(KDECompilerSettings NO_POLICY_SCOPE)
include(ECMQmlModule)

include(FeatureSummary)

option(BUILD_TESTING "Build tests" ON)

find_package(Qt6 6.8 REQUIRED COMPONENTS Core Gui Quick Qml QuickControls2 DBus Network Svg Concurrent Multimedia)
if(BUILD_TESTING)
    find_package(Qt6 6.8 REQUIRED COMPONENTS Test)
endif()
find_package(KF6 6.10 REQUIRED COMPONENTS Kirigami Notifications StatusNotifierItem I18n CoreAddons DBusAddons
             Config WindowSystem)
# Phone book access (optional, read only).
find_package(KF6 6.10 COMPONENTS People)
set_package_properties(KF6People PROPERTIES TYPE RECOMMENDED PURPOSE "Names and photos from the phone book")
find_package(KF6KirigamiAddons 1.4 REQUIRED)
if(COMMAND qt_policy)
    # Extra qmldir files for QML subdirectories (components/, pages/).
    qt_policy(SET QTP0004 NEW)
endif()
# Runtime-only QML modules (not linked): org.kde.prison for QR codes, QtMultimedia for playing voice messages
# (recording links Qt6::Multimedia, see src/models).

# Common interface every C++ part links against (CoreBackend, shared helpers).
add_library(sigmo_common INTERFACE)
target_include_directories(sigmo_common INTERFACE ${CMAKE_CURRENT_SOURCE_DIR}/src)
target_link_libraries(sigmo_common INTERFACE Qt6::Core sigmo_log)

# Voice and video calls: builds Signal's WebRTC (core/webrtc) and RingRTC into libsigmo_calls.so, a private
# library next to the program. Without it the core answers every call command with calls_unavailable.
option(SIGMO_CALLS "Calls (builds WebRTC and RingRTC)" ON)
add_feature_info(Calls SIGMO_CALLS "Voice and video calls through RingRTC and Signal's WebRTC")
if(SIGMO_CALLS)
    set(SIGMO_PRIVATE_LIBDIR "${KDE_INSTALL_LIBDIR}/sigmo")
    list(APPEND CMAKE_INSTALL_RPATH "${KDE_INSTALL_FULL_LIBDIR}/sigmo")
endif()

# Extensions for the tuxling system: background runs from lull instead of wakeups of our own. Off: none of that is
# in the code and the program has no dependency on packages of tuxling.
option(TUXLING "Extensions for the tuxling system (lull)" OFF)
add_feature_info(Tuxling TUXLING "Background runs from lull")
if(TUXLING)
    find_package(LullClient REQUIRED)
endif()

# The chats on a car display: Sigmo answers org.linauto.CarApp1, the car user interface of linauto draws the screens.
# Off: none of that is in the code and the desktop entry does not announce it.
option(LINAUTO "Chats on a car display through linauto (needs liblinauto-car)" ON)
add_feature_info(Linauto LINAUTO "Chats on a car display through linauto")
if(LINAUTO)
    find_package(LinautoCar 1 REQUIRED)
endif()

find_package(Corrosion REQUIRED)
add_subdirectory(core)

add_subdirectory(src)
add_subdirectory(qml)
add_subdirectory(data)

if(BUILD_TESTING)
    enable_testing()
    add_subdirectory(tests)
endif()

feature_summary(WHAT ALL INCLUDE_QUIET_PACKAGES FATAL_ON_MISSING_REQUIRED_PACKAGES)

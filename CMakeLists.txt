# SPDX-License-Identifier: AGPL-3.0-or-later
cmake_minimum_required(VERSION 3.25)
project(sigmo VERSION 0.1.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)

find_package(ECM 6.0 REQUIRED NO_MODULE)
set(CMAKE_MODULE_PATH ${ECM_MODULE_PATH})
include(KDEInstallDirs)
include(KDECMakeSettings)
include(KDECompilerSettings NO_POLICY_SCOPE)
include(ECMQmlModule)

find_package(Qt6 6.8 REQUIRED COMPONENTS Core Gui Quick Qml QuickControls2 DBus Network Svg Concurrent Test)
find_package(KF6 6.10 REQUIRED COMPONENTS Kirigami Notifications StatusNotifierItem I18n CoreAddons DBusAddons
             Config WindowSystem)
find_package(KF6 6.10 COMPONENTS People Contacts Prison)
find_package(KF6KirigamiAddons 1.4 REQUIRED)
find_package(QCoro6 REQUIRED COMPONENTS Core DBus)
find_package(KUnifiedPush)

option(SIGMO_WITH_RUST_CORE "Build and link the Rust core (off: MockCore only, for UI work)" ON)
option(BUILD_TESTING "Build tests" ON)

# Common interface every C++ part links against (CoreBackend, shared helpers).
add_library(sigmo_common INTERFACE)
target_include_directories(sigmo_common INTERFACE ${CMAKE_CURRENT_SOURCE_DIR}/src)
target_link_libraries(sigmo_common INTERFACE Qt6::Core)

if(SIGMO_WITH_RUST_CORE)
    find_package(Corrosion REQUIRED)
    add_subdirectory(core)
endif()

add_subdirectory(src)
add_subdirectory(qml)
add_subdirectory(data)

if(BUILD_TESTING)
    enable_testing()
    add_subdirectory(tests)
endif()

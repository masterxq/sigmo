# SPDX-License-Identifier: AGPL-3.0-or-later
# End-to-end test driver: a Qt generic plugin that lets a test script drive a running Sigmo over its session bus.
# Built by tests/e2e/e2e.sh, not part of the program or of the CI.
cmake_minimum_required(VERSION 3.28)
project(sigmotest LANGUAGES CXX)
set(CMAKE_AUTOMOC ON)
set(CMAKE_CXX_STANDARD 20)
find_package(Qt6 REQUIRED COMPONENTS Gui Qml Quick DBus Test Multimedia)
add_library(sigmotest MODULE sigmotest.cpp)
target_link_libraries(sigmotest PRIVATE Qt6::Gui Qt6::Qml Qt6::Quick Qt6::DBus Qt6::Test Qt6::Multimedia)
set_target_properties(sigmotest PROPERTIES LIBRARY_OUTPUT_DIRECTORY ${CMAKE_BINARY_DIR}/plugins/generic)

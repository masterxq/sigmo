# SPDX-License-Identifier: AGPL-3.0-or-later
# Links the Rust core into a C++ program and checks start, query, command and shutdown without network.
add_executable(sigmo_core_ffi_test ffi_test.cpp)
target_link_libraries(sigmo_core_ffi_test PRIVATE sigmo_core)
add_test(NAME sigmo_core_ffi COMMAND sigmo_core_ffi_test ${CMAKE_CURRENT_BINARY_DIR}/ffi-test-data)

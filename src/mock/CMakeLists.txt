# SPDX-License-Identifier: AGPL-3.0-or-later
# MockCore: CoreBackend with canned data, for UI work and screenshots without a Signal account.
add_library(sigmo_mock STATIC
    MockCore.cpp MockCore.h
    MockImages.cpp MockImages.h
    MockPhoneBook.cpp MockPhoneBook.h
    MockSettings.h
)
target_include_directories(sigmo_mock PUBLIC ${CMAKE_CURRENT_SOURCE_DIR})
target_link_libraries(sigmo_mock PUBLIC sigmo_common sigmo_backend Qt6::Core Qt6::Gui)

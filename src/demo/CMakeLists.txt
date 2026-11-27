# SPDX-License-Identifier: AGPL-3.0-or-later
# Demo mode: Sigmo without a Signal account, isolated from the user's data (sigmo --demo, UI preview, UI tests).
add_library(sigmo_demo STATIC
    DemoSession.cpp DemoSession.h
    DemoPhoneBook.cpp DemoPhoneBook.h
    MockCore.cpp MockCore.h
    MockImages.cpp MockImages.h
)
target_link_libraries(sigmo_demo PUBLIC sigmo_common sigmo_backend sigmo_app Qt6::Core Qt6::Gui
                      PRIVATE KF6::ConfigCore)

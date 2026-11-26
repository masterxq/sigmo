# SPDX-License-Identifier: AGPL-3.0-or-later
add_library(sigmo_app STATIC
    Application.cpp Application.h
)
target_link_libraries(sigmo_app PUBLIC sigmo_common Qt6::Quick PRIVATE KF6::WindowSystem)

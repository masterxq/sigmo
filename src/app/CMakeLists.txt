# SPDX-License-Identifier: AGPL-3.0-or-later
add_library(sigmo_app STATIC
    Application.cpp Application.h
    Services.cpp Services.h
)
target_link_libraries(sigmo_app PUBLIC sigmo_common sigmo_platform sigmo_sync sigmo_bridge Qt6::Quick
                      PRIVATE KF6::WindowSystem)

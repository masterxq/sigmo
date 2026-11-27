# SPDX-License-Identifier: AGPL-3.0-or-later
find_package(Qt6 REQUIRED COMPONENTS Widgets)

add_library(sigmo_app STATIC
    Application.cpp Application.h
    Services.cpp Services.h
    UiSettings.cpp UiSettings.h
    CoreBoot.cpp CoreBoot.h
)
target_link_libraries(sigmo_app PUBLIC sigmo_common sigmo_platform sigmo_sync sigmo_bridge sigmo_models Qt6::Quick
                      PRIVATE KF6::WindowSystem KF6::ConfigCore KF6::I18n)
target_compile_definitions(sigmo_app PRIVATE TRANSLATION_DOMAIN="sigmo")

add_executable(sigmo main.cpp)
target_compile_definitions(sigmo PRIVATE SIGMO_VERSION="${PROJECT_VERSION}" TRANSLATION_DOMAIN="sigmo")
target_link_libraries(sigmo PRIVATE
    sigmo_app sigmo_demo sigmo_models sigmo_qmlplugin
    Qt6::Widgets Qt6::Quick
    KF6::CoreAddons KF6::DBusAddons KF6::I18n KF6::I18nQml
)
install(TARGETS sigmo ${KDE_INSTALL_TARGETS_DEFAULT_ARGS})

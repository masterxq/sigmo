# SPDX-License-Identifier: AGPL-3.0-or-later
# Platform services: network, sleep/wakeup, power, notifications, tray, address book, settings.
add_library(sigmo_platform STATIC
    AddressBook.cpp AddressBook.h
    ContactDirectory.cpp ContactDirectory.h
    CallInhibitor.cpp CallInhibitor.h
    DeviceOrientation.cpp DeviceOrientation.h
    ClockJumpDetector.cpp ClockJumpDetector.h
    LauncherBadge.cpp LauncherBadge.h
    MessageText.cpp MessageText.h
    NetworkMonitor.cpp NetworkMonitor.h
    Notifier.cpp Notifier.h
    PhoneNumbers.cpp PhoneNumbers.h
    PowerState.cpp PowerState.h
    Settings.cpp Settings.h
    SleepMonitor.cpp SleepMonitor.h
    TrayIndicator.cpp TrayIndicator.h
    WakeupScheduler.cpp WakeupScheduler.h
)
target_compile_definitions(sigmo_platform PRIVATE TRANSLATION_DOMAIN="sigmo")
target_link_libraries(sigmo_platform
    PUBLIC
        sigmo_common
        sigmo_sync
        sigmo_backend
        KF6::I18n
        Qt6::Core
        Qt6::DBus
        Qt6::Gui
        KF6::ConfigCore
    PRIVATE
        Qt6::Network
        KF6::Notifications
        KF6::StatusNotifierItem
)
if(TARGET KF6::People)
    target_link_libraries(sigmo_platform PRIVATE KF6::People KF6::PeopleBackend)
    target_compile_definitions(sigmo_platform PRIVATE SIGMO_HAVE_KPEOPLE=1)
else()
    target_compile_definitions(sigmo_platform PRIVATE SIGMO_HAVE_KPEOPLE=0)
endif()
if(TUXLING)
    target_sources(sigmo_platform PRIVATE LullRuns.cpp LullRuns.h)
    target_link_libraries(sigmo_platform PUBLIC Lull::Client)
    target_compile_definitions(sigmo_platform PUBLIC TUXLING)
endif()
if(LINAUTO)
    target_sources(sigmo_platform PRIVATE CarDisplay.cpp CarDisplay.h)
    target_link_libraries(sigmo_platform PUBLIC Linauto::Car)
    target_compile_definitions(sigmo_platform PUBLIC LINAUTO)
endif()

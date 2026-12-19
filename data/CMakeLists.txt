# SPDX-License-Identifier: AGPL-3.0-or-later
# Desktop integration: launcher entry, autostart, D-Bus activation, notification events, AppStream metadata.
option(SIGMO_INSTALL_AUTOSTART "Start Sigmo in the background at login for all users (XDG autostart)" ON)

if(LINAUTO)
    # The launcher entry announces the chats to the car: its only group gets the keys of linauto, and the bus name
    # for the car starts Sigmo in the background.
    file(READ org.sigmo.Sigmo.desktop SIGMO_DESKTOP)
    file(WRITE ${CMAKE_CURRENT_BINARY_DIR}/org.sigmo.Sigmo.desktop
         "${SIGMO_DESKTOP}X-Linauto-Car=template\nX-Linauto-BusName=org.sigmo.Sigmo.Car\nX-Linauto-Api=1\nX-Linauto-Categories=messaging;\n")
    install(FILES ${CMAKE_CURRENT_BINARY_DIR}/org.sigmo.Sigmo.desktop DESTINATION ${KDE_INSTALL_APPDIR})
    configure_file(org.sigmo.Sigmo.Car.service.in ${CMAKE_CURRENT_BINARY_DIR}/org.sigmo.Sigmo.Car.service @ONLY)
    install(FILES ${CMAKE_CURRENT_BINARY_DIR}/org.sigmo.Sigmo.Car.service DESTINATION ${KDE_INSTALL_DBUSSERVICEDIR})
else()
    install(FILES org.sigmo.Sigmo.desktop DESTINATION ${KDE_INSTALL_APPDIR})
endif()
install(FILES org.sigmo.Sigmo.metainfo.xml DESTINATION ${KDE_INSTALL_METAINFODIR})
install(FILES sigmo.notifyrc DESTINATION ${KDE_INSTALL_KNOTIFYRCDIR})

configure_file(org.sigmo.Sigmo.service.in ${CMAKE_CURRENT_BINARY_DIR}/org.sigmo.Sigmo.service @ONLY)
install(FILES ${CMAKE_CURRENT_BINARY_DIR}/org.sigmo.Sigmo.service DESTINATION ${KDE_INSTALL_DBUSSERVICEDIR})

if(SIGMO_INSTALL_AUTOSTART)
    install(FILES org.sigmo.Sigmo-autostart.desktop DESTINATION ${KDE_INSTALL_AUTOSTARTDIR}
            RENAME org.sigmo.Sigmo.desktop)
endif()

# Icons come from the UI track.
if(EXISTS ${CMAKE_CURRENT_SOURCE_DIR}/icons/CMakeLists.txt)
    add_subdirectory(icons)
endif()

if(BUILD_TESTING)
    find_program(DESKTOP_FILE_VALIDATE desktop-file-validate)
    find_program(APPSTREAMCLI appstreamcli)
    if(DESKTOP_FILE_VALIDATE)
        add_test(NAME data-desktop COMMAND ${DESKTOP_FILE_VALIDATE} ${CMAKE_CURRENT_SOURCE_DIR}/org.sigmo.Sigmo.desktop)
        add_test(NAME data-autostart
                 COMMAND ${DESKTOP_FILE_VALIDATE} ${CMAKE_CURRENT_SOURCE_DIR}/org.sigmo.Sigmo-autostart.desktop)
    endif()
    # No homepage yet; add <url type="homepage"> once there is one and drop the override.
    if(APPSTREAMCLI)
        add_test(NAME data-metainfo
                 COMMAND ${APPSTREAMCLI} validate --no-net --override=url-homepage-missing=info ${CMAKE_CURRENT_SOURCE_DIR}/org.sigmo.Sigmo.metainfo.xml)
    endif()
endif()

# SPDX-License-Identifier: AGPL-3.0-or-later
# App icon (scalable plus a bolder variant for small sizes) and monochrome tray icons.
install(FILES org.sigmo.Sigmo.svg DESTINATION ${KDE_INSTALL_ICONDIR}/hicolor/scalable/apps)
foreach(_size 16 22 32)
    install(FILES org.sigmo.Sigmo-small.svg DESTINATION ${KDE_INSTALL_ICONDIR}/hicolor/${_size}x${_size}/apps
            RENAME org.sigmo.Sigmo.svg)
endforeach()
install(FILES sigmo-symbolic.svg sigmo-unread-symbolic.svg DESTINATION ${KDE_INSTALL_ICONDIR}/hicolor/scalable/status)

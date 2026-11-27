# SPDX-License-Identifier: AGPL-3.0-or-later
# Each part builds a static library; the executable is assembled in app/.
add_subdirectory(log)       # logging: categories, handler, anonymisation
add_subdirectory(bridge)    # CoreBridge (QML facade), RustCore      - integration
add_subdirectory(mock)      # MockCore                               - ui track
add_subdirectory(models)    # list models for QML                    - ui track
add_subdirectory(platform)  # network, sleep, wakeup, notify, tray   - platform track
add_subdirectory(sync)      # SyncScheduler                          - platform track
add_subdirectory(app)       # main(), Application, QML engine        - integration

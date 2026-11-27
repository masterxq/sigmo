# SPDX-License-Identifier: AGPL-3.0-or-later
# Each part builds a static library; the executable is assembled in app/.
add_subdirectory(log)       # logging: categories, handler, anonymisation
add_subdirectory(bridge)    # CoreBackend, RustCore, database key
add_subdirectory(models)    # QML API (Sigmo) and list models
add_subdirectory(platform)  # settings, contacts, network, sleep, wakeup, notifications, tray
add_subdirectory(sync)      # SyncScheduler
add_subdirectory(app)       # main(), Application, Services, start-up
add_subdirectory(demo)      # demo mode: sample data, isolated settings

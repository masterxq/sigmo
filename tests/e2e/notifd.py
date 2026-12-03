# SPDX-License-Identifier: AGPL-3.0-or-later
# A notification server for one app of the end-to-end test: owns org.freedesktop.Notifications on the app's
# session bus and writes every Notify and CloseNotification as a JSON line (with the time) into a file, so that the
# scenarios see when a call notification came and went. It shows nothing.
#   notifd.py BUS_ADDRESS_FILE LOG_FILE
import json, sys, time

import dbus, dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

IFACE = 'org.freedesktop.Notifications'


def plain(v):
    """dbus values as JSON values (hints hold bytes for images: only their length)."""
    if isinstance(v, (dbus.ByteArray, bytes)) or (isinstance(v, dbus.Array) and v.signature == 'y'):
        return f'<{len(v)} bytes>'
    if isinstance(v, list):
        return [plain(x) for x in v]
    if isinstance(v, (dbus.Dictionary, dict)):
        return {str(k): plain(x) for k, x in v.items()}
    if isinstance(v, dbus.Struct):
        return [plain(x) for x in v]
    if isinstance(v, (dbus.Boolean, bool)):
        return bool(v)
    if isinstance(v, (int, dbus.Byte)):
        return int(v)
    if isinstance(v, float):
        return float(v)
    return str(v)


class Server(dbus.service.Object):
    def __init__(self, bus, log):
        super().__init__(bus, '/org/freedesktop/Notifications')
        self.log = log
        self.next = 1

    def write(self, **entry):
        entry['t'] = time.time()
        self.log.write(json.dumps(entry) + '\n')
        self.log.flush()

    @dbus.service.method(IFACE, in_signature='', out_signature='as')
    def GetCapabilities(self):
        return ['body', 'actions', 'persistence', 'icon-static', 'inline-reply', 'x-kde-urls']

    @dbus.service.method(IFACE, in_signature='', out_signature='ssss')
    def GetServerInformation(self):
        return ('sigmotest', 'Sigmo', '1', '1.2')

    @dbus.service.method(IFACE, in_signature='susssasa{sv}i', out_signature='u')
    def Notify(self, app, replaces, icon, summary, body, actions, hints, timeout):
        nid = int(replaces) or self.next
        if not replaces:
            self.next += 1
        self.write(op='notify', id=nid, app=str(app), summary=str(summary), body=str(body),
                   actions=plain(actions), hints=plain(hints), timeout=int(timeout))
        return dbus.UInt32(nid)

    @dbus.service.method(IFACE, in_signature='u', out_signature='')
    def CloseNotification(self, nid):
        self.write(op='close', id=int(nid))
        # 3: closed by a call to CloseNotification
        self.NotificationClosed(nid, 3)

    @dbus.service.signal(IFACE, signature='uu')
    def NotificationClosed(self, nid, reason):
        pass

    @dbus.service.signal(IFACE, signature='us')
    def ActionInvoked(self, nid, action):
        pass


def main():
    DBusGMainLoop(set_as_default=True)
    bus = dbus.bus.BusConnection(open(sys.argv[1]).read().strip())
    _name = dbus.service.BusName(IFACE, bus, do_not_queue=True)
    server = Server(bus, open(sys.argv[2], 'a'))
    server.write(op='ready')
    GLib.MainLoop().run()


if __name__ == '__main__':
    main()

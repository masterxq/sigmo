# SPDX-License-Identifier: AGPL-3.0-or-later
# Driver of Sigmo instances that run with the sigmotest plugin (tests/e2e/sigmotest), each on its own session bus.
import dbus, json, sys, time

class App:
    def __init__(self, name, addr_file):
        self.name = name
        addr = open(addr_file).read().strip()
        self.bus = dbus.bus.BusConnection(addr)
        self.o = None

    def obj(self):
        if self.o is None:
            self.o = dbus.Interface(self.bus.get_object('org.sigmo.Sigmo', '/SigmoTest'), 'org.sigmo.Test')
        return self.o

    def ev(self, js):
        r = json.loads(str(self.obj().eval(js)))
        if 'error' in r:
            raise RuntimeError(f"{self.name}: {js}: {r['error']}")
        return r.get('value')

    def settle(self, timeout=10):
        """Waits until no page or layer moves (a tap during the slide-in misses, as in the UI tests)."""
        end = time.time() + timeout
        while time.time() < end:
            try:
                if self.ev('!pageStack.busy && !pageStack.layers.busy'):
                    time.sleep(0.4)
                    if self.ev('!pageStack.busy && !pageStack.layers.busy'):
                        return
            except (dbus.DBusException, RuntimeError):
                pass
            time.sleep(0.2)

    def click(self, name):
        self.settle()
        ok = bool(self.obj().click(name))
        print(f"[{time.strftime('%H:%M:%S')}] {self.name}: click {name} -> {ok}", flush=True)
        return ok

    def grab(self, path):
        return bool(self.obj().grab(path))

    def item_ev(self, name, js):
        r = json.loads(str(self.obj().itemEval(name, js)))
        if 'error' in r:
            raise RuntimeError(f"{self.name}: {name}: {js}: {r['error']}")
        return r.get('value')

    def save_sink(self, js, path):
        return bool(self.obj().saveSink(js, path))

    def save_item_sink(self, name, js, path):
        return bool(self.obj().saveItemSink(name, js, path))

    def items(self):
        return [str(x) for x in self.obj().items()]

    def wait(self, js, timeout=30, every=0.25):
        end = time.time() + timeout
        last = None
        while time.time() < end:
            try:
                last = self.ev(js)
                if last:
                    return last
            except (dbus.DBusException, RuntimeError) as e:
                last = str(e)
            time.sleep(every)
        raise TimeoutError(f"{self.name}: {js} not true after {timeout}s (last {last!r})")

def log(*a):
    print(f"[{time.strftime('%H:%M:%S')}]", *a, flush=True)

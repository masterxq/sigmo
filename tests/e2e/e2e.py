# SPDX-License-Identifier: AGPL-3.0-or-later
# Scenarios of the end-to-end call test, run by e2e.sh: e2e.py RESULTS [SCENARIO...]. App A has 440 Hz as
# microphone and speaks to sink-a, app B 660 Hz and sink-b; the optional app C (a second device of account A)
# 880 Hz and sink-c. Accounts and the group come from the environment (E2E_GROUP), never from this file.
import json, os, re, subprocess, sys, threading, time, traceback

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import numpy as np
from drv import App, log

R = sys.argv[1]
ONLY = sys.argv[2:]
A = App('a', f'{R}/app-a/bus')
B = App('b', f'{R}/app-b/bus')
C = App('c', f'{R}/app-c/bus') if os.path.exists(f'{R}/app-c/bus') else None
APPS = [A, B] + ([C] if C else [])
PEER = {A: B, B: A, C: B}
HZ = {A: 440, B: 660, C: 880}
GROUP = os.environ.get('E2E_GROUP', '')
results = []
# Scenarios that need the second device C.
WITH_C = set()
# Measured times of the scenarios with C (name, what, seconds), listed at the end.
TIMES = []


def shot(app, name):
    app.grab(f'{R}/{name}-{app.name}.png')


def call(app, prop):
    return app.ev(f'Sigmo.call.{prop}')


def wait_state(app, states, timeout=60):
    states = [states] if isinstance(states, str) else states
    app.wait(' || '.join(f'Sigmo.call.state === "{s}"' for s in states), timeout)
    return call(app, 'state')


def wait_item(app, name, timeout=20):
    end = time.time() + timeout
    while time.time() < end:
        if name in app.items():
            return
        time.sleep(0.3)
    raise TimeoutError(f'{app.name}: item {name} not shown')


def peer_thread(app):
    """The chat of app with the other account."""
    return 'c:' + PEER[app].ev('Sigmo.aci')


def group_thread(app):
    if GROUP.startswith('g:'):
        return GROUP
    app.ev('pageStack.layers.clear(); pageStack.pop(pageStack.get(0))')
    app.settle()
    found = app.item_ev('threadList', '(function() { for (let i = 0; i < model.rowCount(); i++) { const t = model.get(i); '
                        f'if (t.title === {GROUP!r}) return t.id; }} return ""; }})()')
    if not found:
        raise RuntimeError(f'{app.name}: no chat titled {GROUP!r}')
    return found


def open_chat(app, thread):
    app.ev(f'openThread("{thread}")')
    wait_item(app, 'callButton')
    time.sleep(1.5)


def summary(app):
    return app.ev('JSON.stringify({state: Sigmo.call.state, reason: Sigmo.call.reason, video: Sigmo.call.video, '
                  'mic: Sigmo.call.mic, local: Sigmo.call.localVideo, remoteVideo: Sigmo.call.remoteVideo, '
                  'remoteAudio: Sigmo.call.remoteAudio, relayed: Sigmo.call.relayed, count: Sigmo.call.count})')


def tone(app, secs=2.0):
    """Dominant frequency and level of what app's speaker (its null sink) plays."""
    raw = subprocess.run(['timeout', str(secs), 'parec', f'--device=sink-{app.name}.monitor', '--raw',
                          '--format=s16le', '--rate=16000', '--channels=1'], capture_output=True).stdout
    x = np.frombuffer(raw, dtype=np.int16).astype(np.float64)
    if len(x) < 1600:
        return 0.0, 0.0
    rms = float(np.sqrt(np.mean(x * x)))
    spec = np.abs(np.fft.rfft(x * np.hanning(len(x))))
    hz = float(np.fft.rfftfreq(len(x), 1 / 16000)[np.argmax(spec[1:]) + 1])
    return round(hz), round(rms)


def hears(app, other=None):
    """app's speaker plays the tone of the other side (default: the other account's app A or B)."""
    other = other or PEER[app]
    hz, rms = tone(app)
    log(f'speaker {app.name}: {hz} Hz, level {rms} (the other side sends {HZ[other]} Hz)')
    return abs(hz - HZ[other]) < 15 and rms > 100


def ensure_idle():
    for app in APPS:
        try:
            if app.ev('Sigmo.call.active'):
                app.ev('Sigmo.call.hangup()')
        except Exception:
            pass
    for app in APPS:
        try:
            app.wait('!Sigmo.call.active', 30)
        except Exception as e:
            log('not idle:', e)
    time.sleep(3)


def check(cond, what):
    log(('ok   ' if cond else 'FAIL ') + what)
    if not cond:
        raise AssertionError(what)


def reasons():
    return call(A, 'reason'), call(B, 'reason')


def scenario(fn):
    if ONLY and fn.__name__ not in ONLY:
        return fn
    if fn.__name__ in WITH_C and not C:
        if ONLY:
            results.append((fn.__name__, 'FAILED: needs the second device (E2E_A2)', 0))
        return fn
    log(f'===== {fn.__name__}')
    t0 = time.time()
    try:
        fn()
        results.append((fn.__name__, 'ok', round(time.time() - t0)))
    except Exception as e:
        traceback.print_exc()
        for app in APPS:
            try:
                shot(app, f'{fn.__name__}-failed')
                log(app.name, summary(app))
            except Exception:
                pass
        results.append((fn.__name__, f'FAILED: {e}', round(time.time() - t0)))
    ensure_idle()
    return fn


def last_call_texts(app, thread):
    """The text of the newest call line in the chat and of the newest row of the call log."""
    open_chat(app, thread)
    texts = [str(t) for t in app.ev('(function() { const out = []; const visit = (i) => { if (i.objectName === "callLineText") '
                                    'out.push({y: i.mapToItem(null, 0, 0).y, text: i.text}); for (const c of i.children) visit(c); }; '
                                    'visit(pageStack.currentItem); out.sort((a, b) => a.y - b.y); '
                                    'return out.map(o => o.text); })()') or []]
    app.ev('openLayer("pages/CallLogPage.qml")')
    wait_item(app, 'callList')
    time.sleep(1.5)
    log_text = app.ev('(function() { const l = []; const visit = (i) => { if (i.objectName === "callLogText") '
                      'l.push({y: i.mapToItem(null, 0, 0).y, text: i.text}); for (const c of i.children) visit(c); }; '
                      'visit(pageStack.layers.currentItem); l.sort((a, b) => a.y - b.y); return l.length ? l[0].text : ""; })()')
    app.ev('pageStack.layers.clear()')
    return (texts[-1] if texts else ''), str(log_text)


def notes(app, since=0.0):
    """What app sent to its notification server (notifd.py) since a time: Notify ("notify") and CloseNotification
    ("close") entries."""
    path = f'{R}/app-{app.name}/notifications.jsonl'
    if not os.path.exists(path):
        return []
    with open(path) as f:
        return [e for e in map(json.loads, f) if e['t'] >= since]


def until(fn, timeout, every=0.05):
    """The first true value of fn() within timeout seconds, else None."""
    end = time.time() + timeout
    while time.time() < end:
        v = fn()
        if v:
            return v
        time.sleep(every)
    return None


def ring_note(app, since):
    """The call notification of app since a time (category call.incoming)."""
    found = [e for e in notes(app, since) if e['op'] == 'notify' and e['hints'].get('category') == 'call.incoming']
    return found[-1] if found else None


class Ringtones:
    """Ringtone streams of the apps: the streams with media.role "event" that canberra plays into an app's sink, from
    PulseAudio's events. A looping ringtone is a new stream for every round."""

    def __init__(self):
        sinks = json.loads(subprocess.run(['pactl', '-f', 'json', 'list', 'sinks'], capture_output=True, text=True).stdout)
        self.sink_names = {s['index']: s['name'] for s in sinks}
        self.open = {}      # stream index -> sink name
        self.events = []    # (time, 'new'|'remove', sink name)
        self.lock = threading.Lock()
        self.proc = subprocess.Popen(['pactl', 'subscribe'], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.proc.stdout:
            m = re.match(r"Event '(new|remove)' on sink-input #(\d+)", line)
            if not m:
                continue
            t, kind, index = time.time(), m.group(1), int(m.group(2))
            if kind == 'new':
                sink = self.ringtone_sink(index)
                if sink:
                    with self.lock:
                        self.open[index] = sink
                        self.events.append((t, 'new', sink))
            else:
                with self.lock:
                    sink = self.open.pop(index, None)
                    if sink:
                        self.events.append((t, 'remove', sink))

    def ringtone_sink(self, index):
        out = subprocess.run(['pactl', '-f', 'json', 'list', 'sink-inputs'], capture_output=True, text=True).stdout
        for si in json.loads(out or '[]'):
            if si['index'] == index and si['properties'].get('media.role') == 'event':
                return self.sink_names.get(si['sink'])
        return None

    def playing(self, app):
        with self.lock:
            return f'sink-{app.name}' in self.open.values()

    def started_since(self, app, since):
        with self.lock:
            return any(t >= since and k == 'new' and s == f'sink-{app.name}' for t, k, s in self.events)

    def stopped(self, app, timeout=30, quiet=2.0):
        """Waits until no ringtone plays for app and none started for `quiet` seconds; the time the last one ended
        (None: it still rings)."""
        end = time.time() + timeout
        while time.time() < end:
            with self.lock:
                mine = [(t, k) for t, k, s in self.events if s == f'sink-{app.name}']
                on = f'sink-{app.name}' in self.open.values()
            if not on and mine and time.time() - mine[-1][0] >= quiet:
                return mine[-1][0]
            time.sleep(0.1)
        return None


SOUND = Ringtones()


def rings_with_sound(apps, since, video=False):
    """Each of apps rings: call state incoming, its call notification is up, the ringtone plays and is heard."""
    for app in apps:
        check(wait_state(app, 'incoming', 45) == 'incoming', f'{app.name} rings')
        check(call(app, 'video') == video, f'{app.name}: a {"video" if video else "voice"} call')
    for app in apps:
        note = until(lambda: ring_note(app, since), 10)
        check(bool(note), f'{app.name}: call notification')
        log(f'{app.name}: notification {note["summary"]!r}, urgency {note["hints"].get("urgency")}, actions {note["actions"][1::2]}')
        check(bool(until(lambda: SOUND.started_since(app, since), 10)), f'{app.name}: the ringtone plays')
    hz, rms = tone(apps[-1], 2.5)
    log(f'{apps[-1].name}: speaker while ringing {hz} Hz, level {rms}')
    check(rms > 100, f'{apps[-1].name}: the ringtone is heard')


def stops_ringing(apps, t0, reason, scenario_name):
    """apps rang and the call was answered (or ended) elsewhere at t0: each ends with reason, its call notification
    closes, the ringtone stops and the call page goes away. Notes the times."""
    ended, page = {}, {}
    end = time.time() + 30
    while time.time() < end and len(page) < len(apps):
        for app in apps:
            if app not in ended and call(app, 'state') == 'ended':
                ended[app] = time.time()
            if app in ended and app not in page and app.ev('!callPageShown'):
                page[app] = time.time()
        time.sleep(0.05)
    for app in apps:
        check(app in ended, f'{app.name}: the call ended')
        check(call(app, 'reason') == reason, f'{app.name}: reason {call(app, "reason")} (expected {reason})')
        check(app in page, f'{app.name}: the call page closed')
        note = ring_note(app, t0 - 120)
        closed = until(lambda: [e['t'] for e in notes(app, t0 - 1) if e['op'] == 'close' and e['id'] == note['id']], 15)
        check(bool(closed), f'{app.name}: the call notification closed')
        quiet = SOUND.stopped(app)
        check(quiet is not None, f'{app.name}: the ringtone stopped')
        hz, rms = tone(app, 2.0)
        log(f'{app.name}: speaker afterwards {hz} Hz, level {rms}')
        check(rms < 50 and not SOUND.playing(app), f'{app.name}: silent')
        for what, t in (('call ended', ended[app]), ('notification closed', closed[0]), ('ringtone stopped', quiet),
                        ('call page closed', page[app])):
            TIMES.append((scenario_name, f'{app.name}: {what}', round(t - t0, 2)))
            log(f'{app.name}: {what} {t - t0:.2f} s after the answer elsewhere')


def call_text(app, c):
    """What app's chat line and call log say for a call c (Style.callText)."""
    return app.ev(f'Style.callText({json.dumps(c)})')


def history_says(app, thread, c):
    """The newest call line of the chat and the call log of app name the call as c."""
    chat, row = last_call_texts(app, thread)
    expected = call_text(app, c)
    log(f'{app.name}: chat line {chat!r}, call log {row!r}')
    check(chat.startswith(expected) and row.startswith(expected), f'{app.name}: the call list says {expected!r}')


# ---------------------------------------------------------------------------------------------------------------
log('waiting for the apps')
for app in APPS:
    app.wait('Sigmo.registered && Sigmo.call.available', 90)
    app.wait('Sigmo.syncState === "connected" || Sigmo.syncState === "idle"', 90)
    log(app.name, 'ready, sync', app.ev('Sigmo.syncState'))
if C:
    check(C.ev('Sigmo.aci') == A.ev('Sigmo.aci'), 'C is a second device of account A')
time.sleep(5)
for app in APPS:
    app.ev('Sigmo.setOptions({calls_relay: false})')


@scenario
def voice_a_to_b_accepted():
    open_chat(A, peer_thread(A))
    check(A.click('callButton'), 'A taps the call button')
    check(wait_state(B, 'incoming', 45) == 'incoming', 'B rings')
    check(wait_state(A, 'ringing', 10) == 'ringing', 'A hears ringing')
    shot(B, 'voice-ringing'); shot(A, 'voice-calling')
    wait_item(B, 'acceptButton')
    check(B.click('acceptButton'), 'B accepts')
    wait_state(A, 'connected', 30); wait_state(B, 'connected', 30)
    log('A', summary(A)); log('B', summary(B))
    time.sleep(3)
    check(hears(A), 'A hears the tone of B')
    check(hears(B), 'B hears the tone of A')
    shot(A, 'voice-connected'); shot(B, 'voice-connected')
    check(A.click('micButton'), 'A mutes')
    B.wait('!Sigmo.call.remoteAudio', 10); check(True, 'B sees A muted')
    time.sleep(2)
    check(not hears(B), 'B no longer hears A')
    check(A.click('micButton'), 'A unmutes')
    B.wait('Sigmo.call.remoteAudio', 10); check(True, 'B sees A unmuted')
    check(A.click('hangupButton'), 'A hangs up')
    wait_state(A, 'ended', 15); wait_state(B, 'ended', 15)
    check(reasons() == ('hangup_local', 'hangup_remote'), f'reasons {reasons()}')


@scenario
def voice_b_to_a_declined():
    open_chat(B, peer_thread(B))
    check(B.click('callButton'), 'B taps the call button')
    check(wait_state(A, 'incoming', 45) == 'incoming', 'A rings')
    wait_item(A, 'declineButton')
    shot(A, 'decline-ringing')
    check(A.click('declineButton'), 'A declines')
    wait_state(A, 'ended', 15); wait_state(B, 'ended', 15)
    shot(B, 'decline-ended')
    check(reasons() == ('declined_local', 'declined_remote'), f'reasons {reasons()}')
    time.sleep(2)
    for app in (A, B):
        chat, row = last_call_texts(app, peer_thread(app))
        log(f'{app.name}: chat line {chat!r}, call log {row!r}')
        check(chat != '' and row.startswith(chat), f'{app.name}: the call log says what the chat says')


@scenario
def voice_a_to_b_unanswered():
    open_chat(A, peer_thread(A))
    check(A.click('callButton'), 'A taps the call button')
    check(wait_state(B, 'incoming', 45) == 'incoming', 'B rings')
    t0 = time.time()
    wait_state(A, 'ended', 120); wait_state(B, 'ended', 30)
    log(f'ended after {time.time() - t0:.0f} s of ringing')
    shot(A, 'unanswered-ended')
    check(reasons() == ('missed', 'missed'), f'reasons {reasons()}')


@scenario
def video_a_to_b():
    open_chat(A, peer_thread(A))
    check(A.click('videoCallButton'), 'A taps the video call button')
    check(wait_state(B, 'incoming', 45) == 'incoming', 'B rings')
    check(call(B, 'video'), 'B sees a video call')
    wait_item(B, 'acceptButton')
    shot(B, 'video-ringing')
    check(B.click('acceptButton'), 'B accepts with video')
    wait_state(A, 'connected', 30); wait_state(B, 'connected', 30)
    for app in (A, B):
        app.wait('Sigmo.call.localVideo && Sigmo.call.remoteVideo', 20)
        app.wait('Sigmo.call.remoteVideoSink && Sigmo.call.remoteVideoSink.videoSize.width > 0', 20)
        log(app.name, summary(app), 'remote picture', app.ev('Sigmo.call.remoteVideoSink.videoSize.width'), 'x',
            app.ev('Sigmo.call.remoteVideoSink.videoSize.height'))
    check(True, "both see the other side's picture")
    shot(A, 'video-connected'); shot(B, 'video-connected')
    for app in (A, B):
        check(app.save_sink('Sigmo.call.remoteVideoSink', f'{R}/video-remote-frame-{app.name}.png'), f'{app.name} saved the received picture')
        check(app.save_sink('Sigmo.call.localVideoSink', f'{R}/video-own-frame-{app.name}.png'), f'{app.name} saved its own picture')
    check(A.click('cameraButton'), 'A turns the camera off')
    B.wait('!Sigmo.call.remoteVideo', 10); check(True, 'B sees the camera of A off')
    check(A.click('cameraButton'), 'A turns the camera on')
    B.wait('Sigmo.call.remoteVideo', 10); check(True, 'B sees the camera of A again')
    check(A.click('switchCameraButton'), 'A switches the camera')
    A.wait('!Sigmo.call.frontCamera', 5)
    check(B.click('micButton'), 'B mutes')
    A.wait('!Sigmo.call.remoteAudio', 10); check(True, 'A sees B muted')
    check(B.click('micButton'), 'B unmutes')
    A.wait('Sigmo.call.remoteAudio', 10)
    time.sleep(2)
    check(hears(A) and hears(B), 'both hear each other in the video call')
    check(B.click('hangupButton'), 'B hangs up')
    wait_state(A, 'ended', 15); wait_state(B, 'ended', 15)
    check(reasons() == ('hangup_remote', 'hangup_local'), f'reasons {reasons()}')


@scenario
def video_b_to_a_relayed():
    """A has "Calls through Signal servers" on: its media only go through its TURN allocation."""
    A.ev('Sigmo.setOptions({calls_relay: true})')
    A.wait('Sigmo.options.calls_relay === true', 10)
    try:
        open_chat(B, peer_thread(B))
        check(B.click('videoCallButton'), 'B taps the video call button')
        check(wait_state(A, 'incoming', 45) == 'incoming', 'A rings')
        wait_item(A, 'acceptButton')
        check(A.click('acceptButton'), 'A accepts with video')
        wait_state(A, 'connected', 45); wait_state(B, 'connected', 45)
        A.wait('Sigmo.call.relayed', 20)
        for app in (A, B):
            app.wait('Sigmo.call.remoteVideoSink && Sigmo.call.remoteVideoSink.videoSize.width > 0', 30)
            log(app.name, summary(app))
        check(call(A, 'relayed'), 'A talks through TURN')
        time.sleep(2)
        check(hears(A), 'A hears B through the relay')
        check(hears(B), 'B hears A through the relay')
        shot(A, 'relayed-connected')
        A.save_sink('Sigmo.call.remoteVideoSink', f'{R}/relayed-remote-frame-a.png')
        check(A.click('hangupButton'), 'A hangs up')
        wait_state(A, 'ended', 15); wait_state(B, 'ended', 15)
    finally:
        A.ev('Sigmo.setOptions({calls_relay: false})')


@scenario
def lists_and_chat_lines():
    for app in (A, B):
        open_chat(app, peer_thread(app))
        time.sleep(1)
        shot(app, 'chat-lines')
        app.ev('openLayer("pages/CallLogPage.qml")')
        wait_item(app, 'callList')
        time.sleep(1.5)
        shot(app, 'call-log')
        app.ev('pageStack.layers.clear()')


def participant_pictures(app, timeout=30):
    """Waits for the picture of the first other device in app's tiles and saves it."""
    app.wait('Sigmo.call.participants && Sigmo.call.participants.rowCount() > 0', timeout)
    end = time.time() + timeout
    size = 0
    while time.time() < end:
        try:
            size = app.item_ev('participantVideo', 'videoSink && videoSink.videoSize.width > 0 ? videoSink.videoSize.width + "x" + videoSink.videoSize.height : 0')
        except RuntimeError:
            size = 0
        if size:
            break
        time.sleep(0.5)
    log(f'{app.name}: participant picture {size}')
    if not size:
        for name, js in (('callTile', 'JSON.stringify({demuxId: demuxId, video: video, width: width, height: height})'),
                         ('participantVideo', 'visible + " " + width + "x" + height + " sink " + !!videoSink')):
            try:
                log(f'{app.name}: {name}', app.item_ev(name, js))
            except RuntimeError as e:
                log(f'{app.name}: {name}: {e}')
    return bool(size) and app.save_item_sink('participantVideo', 'videoSink', f'{R}/group-participant-frame-{app.name}.png')


@scenario
def group_video_call():
    open_chat(A, group_thread(A))
    check(A.click('videoCallButton'), 'A starts a group video call')
    wait_state(A, 'connected', 45)
    check(call(A, 'group'), 'A is in a group call')
    check(wait_state(B, 'incoming', 45) == 'incoming', 'B rings')
    log('B rings, ringer', call(B, 'ringerName'))
    wait_item(B, 'acceptButton')
    shot(B, 'group-ringing')
    check(B.click('acceptButton'), 'B joins')
    wait_state(B, 'connected', 45)
    # A ring does not say whether the call has video: B joins without camera and turns it on.
    check(B.click('cameraButton'), 'B turns the camera on')
    B.wait('Sigmo.call.localVideo', 10)
    check(participant_pictures(A), "A sees B's picture in its tile")
    check(participant_pictures(B), "B sees A's picture in its tile")
    log('A', summary(A)); log('B', summary(B))
    time.sleep(2)
    check(hears(A) and hears(B), 'both hear each other in the group call')
    shot(A, 'group-connected'); shot(B, 'group-connected')
    check(B.click('micButton'), 'B mutes')
    wait_item(A, 'participantMuted')
    check(True, 'A sees B muted in its tile')
    check(B.click('micButton'), 'B unmutes')
    check(B.click('hangupButton'), 'B leaves')
    wait_state(B, 'ended', 15)
    A.wait('Sigmo.call.count <= 1', 30)
    check(A.click('hangupButton'), 'A leaves')
    wait_state(A, 'ended', 15)
    check(reasons() == ('hangup_local', 'hangup_local'), f'reasons {reasons()}')


@scenario
def group_call_back():
    """'Call back' on a group call: joins only the running call, else opens the group's chat."""
    ga, gb = group_thread(A), group_thread(B)
    # No call runs in the group (the scenarios before left theirs).
    open_chat(B, peer_thread(B))
    time.sleep(5)
    B.ev(f'Sigmo.call.callBack("{gb}", false)')
    B.wait(f'Sigmo.activeThread === "{gb}"', 20)
    check(True, 'without a running call, call back opens the group chat')
    time.sleep(5)
    check(not call(B, 'active'), 'and starts no call')
    check(not call(A, 'active'), 'nothing rings at A')

    # A call runs: call back joins it, without ringing anybody. Started again this soon, Signal's SFU keeps the
    # era of the call before, and with it the ring id, whose ring has ended: it may not ring at B (as on Desktop).
    time.sleep(5)
    open_chat(A, ga)
    check(A.click('callButton'), 'A starts a group call')
    wait_state(A, 'connected', 45)
    try:
        wait_state(B, 'incoming', 15)
        wait_item(B, 'declineButton')
        check(B.click('declineButton'), 'B declines the ring')
        wait_state(B, 'ended', 15)
    except TimeoutError:
        log('no ring at B (the same era as the call before)')
    time.sleep(3)
    B.ev(f'Sigmo.call.callBack("{gb}", false)')
    check(wait_state(B, 'connected', 45) == 'connected', 'call back joins the running call')
    A.wait('Sigmo.call.count >= 2', 30)
    check(True, 'A sees B in the call')
    shot(B, 'group-call-back-joined')
    check(B.click('hangupButton'), 'B leaves')
    check(A.click('hangupButton'), 'A leaves')
    wait_state(A, 'ended', 15); wait_state(B, 'ended', 15)


# ---- a second device of account A (C): it rings together with A and goes quiet when the call is answered,
# declined or ended elsewhere

def with_c(fn):
    WITH_C.add(fn.__name__)
    return scenario(fn)


def b_calls_a(video=False):
    """B calls account A; A and its second device C ring. Returns the time B started the call."""
    open_chat(B, peer_thread(B))
    t = time.time()
    check(B.click('videoCallButton' if video else 'callButton'), f'B taps the {"video " if video else ""}call button')
    rings_with_sound([A, C], t, video)
    check(wait_state(B, 'ringing', 10) == 'ringing', 'B hears ringing')
    return t


@with_c
def answered_on_another_device():
    since = b_calls_a()
    shot(C, 'elsewhere-ringing')
    wait_item(A, 'acceptButton')
    t0 = time.time()
    check(A.click('acceptButton'), 'A accepts')
    stops_ringing([C], t0, 'accepted_elsewhere', 'answered_on_another_device')
    wait_state(A, 'connected', 30); wait_state(B, 'connected', 30)
    TIMES.append(('answered_on_another_device', 'a: connected', round(time.time() - t0, 2)))
    time.sleep(2)
    check(hears(A) and hears(B), 'A and B hear each other')
    check(not [e for e in notes(C, since) if e['op'] == 'notify' and e['hints'].get('category') != 'call.incoming'],
          'C shows no missed call')
    check(A.click('hangupButton'), 'A hangs up')
    wait_state(B, 'ended', 15)
    time.sleep(3)
    history_says(C, peer_thread(C), {'direction': 'incoming', 'outcome': 'accepted', 'video': False, 'group': False})


@with_c
def declined_on_another_device():
    since = b_calls_a()
    wait_item(A, 'declineButton')
    t0 = time.time()
    check(A.click('declineButton'), 'A declines')
    stops_ringing([C], t0, 'declined_elsewhere', 'declined_on_another_device')
    wait_state(B, 'ended', 15)
    check(call(B, 'reason') == 'declined_remote', f'B: reason {call(B, "reason")}')
    check(not [e for e in notes(C, since) if e['op'] == 'notify' and e['hints'].get('category') != 'call.incoming'],
          'C shows no missed call')
    time.sleep(3)
    # As Signal Desktop: a call declined on another device is a missed one here.
    history_says(C, peer_thread(C), {'direction': 'incoming', 'outcome': 'missed', 'video': False, 'group': False})


@with_c
def caller_gives_up():
    # A missed call is noted like a message: not while its chat is on screen.
    for app in (A, C):
        app.ev('pageStack.layers.clear(); pageStack.pop(pageStack.get(0))')
    since = b_calls_a()
    time.sleep(3)
    t0 = time.time()
    check(B.click('hangupButton'), 'B hangs up while A and C ring')
    stops_ringing([C, A], t0, 'missed', 'caller_gives_up')
    for app in (A, C):
        missed = until(lambda: [e for e in notes(app, since) if e['op'] == 'notify' and e['hints'].get('category') != 'call.incoming'], 10)
        check(bool(missed), f'{app.name} shows a missed call')
        log(f'{app.name}: missed call notification {missed[-1]["summary"]!r}')
    history_says(C, peer_thread(C), {'direction': 'incoming', 'outcome': 'missed', 'video': False, 'group': False})


@with_c
def video_answered_on_another_device():
    b_calls_a(video=True)
    wait_item(A, 'acceptButton')
    t0 = time.time()
    check(A.click('acceptButton'), 'A accepts with video')
    stops_ringing([C], t0, 'accepted_elsewhere', 'video_answered_on_another_device')
    wait_state(A, 'connected', 30); wait_state(B, 'connected', 30)
    for app in (A, B):
        app.wait('Sigmo.call.remoteVideoSink && Sigmo.call.remoteVideoSink.videoSize.width > 0', 20)
    check(True, 'A and B see each other')
    check(B.click('hangupButton'), 'B hangs up')
    wait_state(A, 'ended', 15)
    time.sleep(3)
    history_says(C, peer_thread(C), {'direction': 'incoming', 'outcome': 'accepted', 'video': True, 'group': False})


@with_c
def second_device_answers():
    """Answered on the second device C: the primary device A goes quiet."""
    b_calls_a()
    wait_item(C, 'acceptButton')
    t0 = time.time()
    check(C.click('acceptButton'), 'C accepts')
    stops_ringing([A], t0, 'accepted_elsewhere', 'second_device_answers')
    wait_state(C, 'connected', 30); wait_state(B, 'connected', 30)
    time.sleep(2)
    check(hears(C) and hears(B, C), 'C and B hear each other')
    check(C.click('hangupButton'), 'C hangs up')
    wait_state(B, 'ended', 15)


@with_c
def group_ring_answered_on_another_device():
    open_chat(B, group_thread(B))
    since = time.time()
    check(B.click('callButton'), 'B starts a group call that rings')
    wait_state(B, 'connected', 45)
    try:
        rings_with_sound([A, C], since)
    except AssertionError:
        # Started again soon after a call of the group, Signal's SFU may keep its era and ring id, whose ring has
        # ended: then nothing rings (as on Desktop). Wait for a new era.
        check(B.click('hangupButton'), 'B leaves (no ring, the era of the call before)')
        wait_state(B, 'ended', 15)
        raise
    wait_item(A, 'acceptButton')
    t0 = time.time()
    check(A.click('acceptButton'), 'A joins')
    stops_ringing([C], t0, 'accepted_elsewhere', 'group_ring_answered_on_another_device')
    check(wait_state(A, 'connected', 45) == 'connected', 'A is in the call')
    B.wait('Sigmo.call.count >= 2', 30)
    check(A.click('hangupButton'), 'A leaves')
    check(B.click('hangupButton'), 'B leaves')
    wait_state(A, 'ended', 15); wait_state(B, 'ended', 15)
    time.sleep(3)
    history_says(C, group_thread(C), {'direction': 'incoming', 'outcome': 'accepted', 'video': False, 'group': True})


log('===== results')
for name, res, secs in results:
    log(f'{name}: {res} ({secs} s)')
for name, what, secs in TIMES:
    log(f'{name}: {what} after {secs} s')
SOUND.proc.terminate()
sys.exit(0 if results and all(r == 'ok' for _, r, _ in results) else 1)

# SPDX-License-Identifier: AGPL-3.0-or-later
# Scenarios of the end-to-end call test, run by e2e.sh: e2e.py RESULTS [SCENARIO...]. App A has 440 Hz as
# microphone and speaks to sink-a, app B 660 Hz and sink-b. Accounts and the group come from the environment
# (E2E_GROUP), never from this file.
import os, subprocess, sys, time, traceback

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import numpy as np
from drv import App, log

R = sys.argv[1]
ONLY = sys.argv[2:]
A = App('a', f'{R}/app-a/bus')
B = App('b', f'{R}/app-b/bus')
PEER = {A: B, B: A}
HZ = {A: 440, B: 660}
GROUP = os.environ.get('E2E_GROUP', '')
results = []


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


def hears(app):
    """app's speaker plays the other side's tone."""
    hz, rms = tone(app)
    log(f'speaker {app.name}: {hz} Hz, level {rms} (the other side sends {HZ[PEER[app]]} Hz)')
    return abs(hz - HZ[PEER[app]]) < 15 and rms > 100


def ensure_idle():
    for app in (A, B):
        try:
            if app.ev('Sigmo.call.active'):
                app.ev('Sigmo.call.hangup()')
        except Exception:
            pass
    for app in (A, B):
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
    log(f'===== {fn.__name__}')
    t0 = time.time()
    try:
        fn()
        results.append((fn.__name__, 'ok', round(time.time() - t0)))
    except Exception as e:
        traceback.print_exc()
        for app in (A, B):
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


# ---------------------------------------------------------------------------------------------------------------
log('waiting for both apps')
for app in (A, B):
    app.wait('Sigmo.registered && Sigmo.call.available', 90)
    app.wait('Sigmo.syncState === "connected" || Sigmo.syncState === "idle"', 90)
    log(app.name, 'ready, sync', app.ev('Sigmo.syncState'))
time.sleep(5)
for app in (A, B):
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


log('===== results')
for name, res, secs in results:
    log(f'{name}: {res} ({secs} s)')
sys.exit(0 if results and all(r == 'ok' for _, r, _ in results) else 1)

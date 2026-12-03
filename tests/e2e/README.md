<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# End-to-end call tests

Two Sigmo GUIs with two real, registered Signal accounts call each other on one machine: 1:1 voice and video,
declined, unanswered, "Calls through Signal servers", a group video call with the participants' pictures, and "Call back" in a
group (joins only a running call, else opens the group's chat). With a third GUI, a linked second device of the
first account, the call rings on two devices of one account, and the scenarios check that the device that did not
answer goes quiet at once: answered, declined or left by the caller elsewhere, a video call, a group ring, and the
other way round. Not part of the CI or of `ctest`: they need real accounts and the Signal servers.

How it runs (`e2e.sh`):
- The apps run offscreen (`QT_QPA_PLATFORM=offscreen`), each on a session bus of its own without activatable
  services and with its own XDG folders; no window, portal or secret service of the desktop is touched. Each uses
  the test camera (`SIGMO_CAMERA_SOURCE=test`) and gets Sigmo's notification events (`data/sigmo.notifyrc`).
- `notifd.py` is the notification server on each app's bus: it shows nothing and writes every `Notify` and
  `CloseNotification` with its time into `app-*/notifications.jsonl`.
- Sound only through a private PulseAudio started by the script without its default configuration: per app a sine
  source as microphone (A 440 Hz, B 660 Hz, C 880 Hz) and a null sink as speaker, which also gets the ringtone
  (KNotifications plays it through canberra). The scenarios record the sinks with `parec` and check the other side's
  frequency, and follow the ringtone's streams (`media.role` "event") with `pactl subscribe`. No sound device of the
  machine is opened.
- `sigmotest/` is a Qt generic plugin (`QT_QPA_GENERIC_PLUGINS=sigmotest`), built by the script, that offers the
  object `/SigmoTest` on the app's bus: evaluate QML expressions, click items by `objectName`, save screenshots and
  frames of video sinks. `drv.py` drives it, `e2e.py` holds the scenarios.

Needs: the program built with calls (`SIGMO_CALLS=ON`), CMake/Ninja and Qt development files for the plugin,
`pulseaudio` (or a command that runs it), `pactl`/`parec`, `dbus-run-session`, Python 3 with `dbus`, `gi` (main loop
of the notification server) and `numpy`, the sound theme `ocean` (the ringtone).

```sh
E2E_A=/path/to/account-a/data E2E_B=/path/to/account-b/data E2E_OUT=/path/to/results \
E2E_GROUP="Test group" E2E_LOCK=/path/to/accounts.lock SIGMO_BIN=build/bin/sigmo \
  tests/e2e/e2e.sh [scenario ...]
```

- `E2E_A`, `E2E_B`: data folders of the two accounts (`--data-dir`, with `database.key`; started with
  `--no-wallet`). `E2E_A2` (optional): data folder of a second device linked to account A (app C), for the
  scenarios with three apps; without it they are left out (named explicitly, they fail). Each account must not run in another process at the same time; `E2E_LOCK` (optional) is a lock
  file shared with other users of the accounts, `E2E_WHO` is written into it.
- `E2E_GROUP`: a group both accounts are members of (title or thread id `g:…`), for `group_video_call` and
  `group_call_back`.
- `E2E_OUT`: results, one folder per run: `e2e.log`, the apps' logs, screenshots, received pictures.
- `PULSEAUDIO`: when the daemon is not installed as `pulseaudio`, a command (e.g. a wrapper script) that runs it
  with the arguments it is given.

Scenarios (all without arguments): `voice_a_to_b_accepted`, `voice_b_to_a_declined`, `voice_a_to_b_unanswered`,
`video_a_to_b`, `video_b_to_a_relayed`, `lists_and_chat_lines`, `group_video_call`, `group_call_back`.
Group calls started in quick succession can share one call id (Signal's SFU keeps the call's era for a while).

With `E2E_A2` (B calls account A, A and C ring with notification and ringtone):
- `answered_on_another_device`: A accepts; C ends with `accepted_elsewhere`, A and B talk.
- `declined_on_another_device`: A declines; C ends with `declined_elsewhere`.
- `caller_gives_up`: B hangs up while A and C ring; both end with `missed` and note a missed call.
- `video_answered_on_another_device`: the same as the first with a video call.
- `second_device_answers`: C accepts, A ends with `accepted_elsewhere`.
- `group_ring_answered_on_another_device`: B starts a group call in `E2E_GROUP` that rings; A joins, C ends.

Each time the device that did not answer must end the call, close its call notification, stop the ringtone (and be
silent afterwards) and close the call page; the run lists these times after the moment of the answer.

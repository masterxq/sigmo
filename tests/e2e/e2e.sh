#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# tests/e2e/e2e.sh [SCENARIO...]: end-to-end call test of two Sigmo GUIs with two real Signal accounts A and B
# (see README.md), optionally with a third GUI C, a linked second device of account A. All run offscreen, each on a
# session bus of its own with its own XDG folders and a notification server of the test (notifd.py); sound only
# through a private PulseAudio started here: per app a sine source as microphone (A 440 Hz, B 660 Hz, C 880 Hz) and
# a null sink as speaker, which also gets the ringtone; no device of the machine. e2e.py drives them through the
# sigmotest plugin. Without arguments every scenario runs.
#
# Environment:
#   E2E_A, E2E_B   data folders of the two accounts (registered Sigmo accounts with database.key, run with
#                  --no-wallet); each account must not be used by another process meanwhile
#   E2E_A2         optional: data folder of a second device linked to account A, for the scenarios with three
#                  apps (a call answered on another device)
#   E2E_OUT        folder for the results (a subfolder per run: logs, screenshots, received pictures)
#   E2E_GROUP      a group of both accounts for the group call scenarios: its title or its thread id ("g:…")
#   E2E_LOCK       optional lock file; the run refuses to start while it exists, creates it and removes it at the end
#   E2E_WHO        who runs the test, written into the lock file (default "e2e")
#   SIGMO_BIN      the program (default: build/bin/sigmo of this checkout)
#   PULSEAUDIO     command that runs a PulseAudio daemon (default: pulseaudio); it gets the options to run
#                  privately, without the machine's sound devices
#   SIGMO_LOG      log filter of both apps (default info)
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
: "${E2E_A:?data folder of account A}" "${E2E_B:?data folder of account B}" "${E2E_OUT:?folder for the results}"
BIN=${SIGMO_BIN:-$HERE/../../build/bin/sigmo}
PULSEAUDIO=${PULSEAUDIO:-pulseaudio}
[ -x "$BIN" ] || { echo "no program at $BIN (SIGMO_BIN)"; exit 2; }
R=$E2E_OUT/$(date +%Y%m%d-%H%M%S)
mkdir -p "$R"

if [ -n "${E2E_LOCK:-}" ]; then
	if ! (set -o noclobber; echo "${E2E_WHO:-e2e} $(date -Is) e2e pid $$" > "$E2E_LOCK") 2> /dev/null; then
		echo "accounts busy: $(cat "$E2E_LOCK")"
		exit 3
	fi
fi
PIDS=()
cleanup() {
	# the apps first (SIGTERM stops the core cleanly), then their buses and the sound server
	for n in a b c; do [ -s "$R/app-$n/pid" ] && kill "$(cat "$R/app-$n/pid")" 2> /dev/null; done
	sleep 4
	for p in "${PIDS[@]}"; do kill "$p" 2> /dev/null; done
	sleep 2
	for p in "${PIDS[@]}"; do kill -9 "$p" 2> /dev/null; done
	[ -n "${E2E_LOCK:-}" ] && rm -f "$E2E_LOCK"
}
trap cleanup EXIT

# the test driver plugin
PLUGIN=$E2E_OUT/sigmotest-build
{ cmake -S "$HERE/sigmotest" -B "$PLUGIN" -G Ninja -DCMAKE_BUILD_TYPE=Release && ninja -C "$PLUGIN"; } > "$R/plugin-build.log" 2>&1 \
	|| { echo "cannot build the sigmotest plugin, see $R/plugin-build.log"; exit 4; }

# private PulseAudio: no default script (no device modules), only the socket and the modules loaded below
PA=$R/pulse
mkdir -p "$PA/home" "$PA/run"
chmod 700 "$PA/run"
SOCK=$PA/native
env -u DBUS_SESSION_BUS_ADDRESS -u DISPLAY -u WAYLAND_DISPLAY HOME="$PA/home" XDG_RUNTIME_DIR="$PA/run" \
	XDG_CONFIG_HOME="$PA/home" setsid $PULSEAUDIO -n --daemonize=no --exit-idle-time=-1 --use-pid-file=no --system=no \
	-L "module-native-protocol-unix auth-anonymous=1 socket=$SOCK" -L "module-null-sink sink_name=idle" \
	> "$R/pulse.log" 2>&1 &
PIDS+=($!)
export PULSE_SERVER=unix:$SOCK
for _ in $(seq 50); do pactl info > /dev/null 2>&1 && break; sleep 0.2; done
pactl info > /dev/null 2>&1 || { echo "the private PulseAudio did not start, see $R/pulse.log"; exit 4; }
for k in a:440 b:660 c:880; do
	n=${k%%:*}
	pactl load-module module-null-sink sink_name=sink-$n > /dev/null
	pactl load-module module-sine-source source_name=mic-$n frequency=${k##*:} > /dev/null
done
pactl list short sinks > "$R/pulse-devices.txt"
pactl list short sources >> "$R/pulse-devices.txt"
# A session bus without activatable services: nothing of the desktop (portals, secret service) starts on it.
cat > "$R/bus.conf" << 'EOF'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
EOF
# ALSA without devices, for anything that tries it
printf 'pcm.!default { type null }\nctl.!default { type hw card 99 }\n' > "$R/asound-null.conf"

start() { # a|b|c data-folder
	local n=$1 data=$2 S=$R/app-$1
	mkdir -p "$S"/{cfg,data,cache,state,run}
	chmod 700 "$S/run"
	# the app's notification events (as installed), sounds on: the ringtone plays through canberra into the app's
	# null sink
	mkdir -p "$S/data/knotifications6"
	cp "$HERE/../../data/sigmo.notifyrc" "$S/data/knotifications6/"
	printf '[Sounds]\nEnable=true\nTheme=ocean\n[Icons]\nTheme=breeze\n' > "$S/cfg/kdeglobals"
	dbus-run-session --config-file="$R/bus.conf" -- env -u WAYLAND_DISPLAY -u DISPLAY bash -c "echo \$DBUS_SESSION_BUS_ADDRESS > $S/bus; echo \$\$ > $S/pid; exec env \
		QT_QPA_PLATFORM=offscreen QT_QPA_PLATFORMTHEME=kde QT_PLUGIN_PATH=\${QT_PLUGIN_PATH:+\$QT_PLUGIN_PATH:}$PLUGIN/plugins QT_QPA_GENERIC_PLUGINS=sigmotest \
		DBUS_SYSTEM_BUS_ADDRESS=unix:path=/nonexistent XDG_RUNTIME_DIR=$S/run XDG_CONFIG_HOME=$S/cfg XDG_DATA_HOME=$S/data \
		XDG_CACHE_HOME=$S/cache XDG_STATE_HOME=$S/state SIGMO_CAMERA_SOURCE=test SIGMO_LOG=${SIGMO_LOG:-info} \
		PULSE_SERVER=unix:$SOCK PULSE_SINK=sink-$n PULSE_SOURCE=mic-$n ALSA_CONFIG_PATH=$R/asound-null.conf CANBERRA_DRIVER=pulse \
		$BIN --data-dir $data --no-wallet" > "$S/app.log" 2>&1 &
	PIDS+=($!)
	# the notification server on the app's bus, before the app's first notification
	for _ in $(seq 50); do [ -s "$S/bus" ] && break; sleep 0.1; done
	python3 -I -B "$HERE/notifd.py" "$S/bus" "$S/notifications.jsonl" 2> "$S/notifd.log" &
	PIDS+=($!)
}
start a "$E2E_A"
start b "$E2E_B"
[ -n "${E2E_A2:-}" ] && start c "$E2E_A2"
sleep 2
python3 -I -B "$HERE/e2e.py" "$R" "$@" 2>&1 | tee "$R/e2e.log"
rc=${PIPESTATUS[0]}
pactl list sink-inputs > "$R/pulse-sink-inputs-end.txt" 2>&1
exit "$rc"

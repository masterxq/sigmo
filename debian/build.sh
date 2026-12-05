#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# debian/build.sh [OUT]: build the Debian package of the committed HEAD in a
# throwaway debian:forky container for this machine's architecture, into OUT
# (default ../sigmo-deb). The arm64 package comes from GitHub Actions, which
# runs this on an arm64 machine. Uncommitted changes are not part of the build.
#
# The container uses the package sources of the phone image: Debian testing,
# Mobian (source and key from mobian-archive-keyring in Debian) and the APT
# registry tuxling on Codeberg (key debian/tuxling-registry.asc, fingerprint
# F0D85C02BABC5EF196CD5622702460EA27D00B4F), pinned to 1001 for what it builds for
# the architecture, so that its versions of Qt, KDE Frameworks and the rest win
# as they do on the phone.
#
# The version is <project version in CMakeLists.txt>+git<commit date UTC,
# YYYYMMDD.HHMMSS>.g<commit>, so every later commit builds a higher version.
# Before the build the container vendors every crate of core/Cargo.lock
# (crates.io and git sources) plus cxxbridge-cmd in the version of cxx with
# its own Cargo.lock (corrosion_add_cxxbridge runs "cargo install
# cxxbridge-cmd" when no matching cxxbridge is installed) and the crates of
# cubeb's PulseAudio backend, which cubeb-sys builds with a cargo of its own,
# into vendor/, with .cargo/config.toml pointing cargo there; the package
# build itself runs cargo offline (debian/rules). The sources of Signal's
# WebRTC (core/webrtc/fetch.sh) go into core/third_party/webrtc likewise, so
# the source package builds without network.
#
# Environment:
#   IMAGE             container image (default debian:$SUITE); give a digest
#                     to build for another architecture than the local tag
#   SUITE             Debian suite (default forky)
#   SIGMO_CARGO_HOME  host directory kept as cargo home for vendoring (cache
#                     of downloaded crates and git sources); default: none
#   SIGMO_SCCACHE_DIR host directory kept as sccache cache (Rust, C and C++
#                     objects); default: none, no compiler cache
#   SIGMO_WEBRTC_SOURCES host directory kept as cache of the WebRTC sources;
#                     default: none
#   SCCACHE_CACHE_SIZE  size limit of that cache (default 3G)
#   DOCKER_RUN_OPTS   further options of docker run, e.g. "--memory 6g"
#   PARALLEL          parallel build jobs (default: number of CPUs); fewer
#                     when the memory limit is below about 1 GB per job
set -euo pipefail
cd "$(dirname "$0")/.."
ARCH=${ARCH:-$(case $(uname -m) in aarch64) echo arm64 ;; x86_64) echo amd64 ;; *) uname -m ;; esac)}
SUITE=${SUITE:-forky}
IMAGE=${IMAGE:-debian:$SUITE}
OUT=$(mkdir -p "${1:-../sigmo-deb}" && cd "${1:-../sigmo-deb}" && pwd)
fail() { echo "build.sh: $*" >&2; exit 1; }

[ -z "$(git status --porcelain --untracked-files=no)" ] \
	|| echo "build.sh: uncommitted changes are left out, building HEAD" >&2
up=$(git show HEAD:CMakeLists.txt | sed -n 's/^project(sigmo VERSION \([0-9.]*\).*/\1/p' | head -1)
[ -n "$up" ] || fail "no project(sigmo VERSION ...) in CMakeLists.txt"
stamp=$(TZ=UTC git log -1 --date=format-local:%Y%m%d.%H%M%S --format=%cd HEAD)
rev=$(git rev-parse --short=7 HEAD)
V=$up+git$stamp.g$rev
echo "sigmo $V for $ARCH"

W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
# The same source path in every build, so that the compiler cache hits (absolute paths are part of its keys).
S=$W/sigmo
mkdir -p "$S"
git archive HEAD | tar -x -C "$S"
[ ! -e "$S/vendor" ] && [ ! -e "$S/.cargo" ] || fail "vendor/ or .cargo/ is part of the repository"
cp debian/tuxling-registry.asc "$W/tuxling-registry.asc"

# This build's changelog entry, dated by the commit
branch=$(git rev-parse --abbrev-ref HEAD)
{
	printf 'sigmo (%s) %s; urgency=medium\n\n' "$V" "$SUITE"
	printf '  * Build of %s at %s.\n\n' "$branch" "$(git rev-parse HEAD)"
	printf ' -- %s  %s\n\n' "$(sed -n 's/^Maintainer: //p' debian/control)" "$(git log -1 --format=%cD HEAD)"
	cat debian/changelog
} > "$S/debian/changelog"

CH=$W/cargo-home
if [ -n "${SIGMO_CARGO_HOME:-}" ]; then
	mkdir -p "$SIGMO_CARGO_HOME"
	CH=$(cd "$SIGMO_CARGO_HOME" && pwd)
fi

cat > "$W/inner.sh" <<'EOF'
set -eu
trap 'chown -R "$HUID:$HGID" /out /b /cargo /sccache /webrtc' EXIT
export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8
log() { echo "== $*"; }
apt() { apt-get "$@" >> /b/apt.log 2>&1 || { tail -40 /b/apt.log; exit 1; }; }

log "package sources: Debian $SUITE, Mobian, tuxling (pin 1001 for what it builds here)"
apt update
apt install -y --no-install-recommends ca-certificates mobian-archive-keyring
[ -f /etc/apt/sources.list.d/mobian.sources ] || { echo "mobian-archive-keyring brought no mobian.sources"; exit 1; }
install -m 644 /b/tuxling-registry.asc /usr/share/keyrings/tuxling-registry.asc
printf '%s\n' 'Types: deb' 'URIs: https://codeberg.org/api/packages/tuxling/debian' 'Suites: testing' \
	'Components: main' 'Signed-By: /usr/share/keyrings/tuxling-registry.asc' > /etc/apt/sources.list.d/tuxling.sources
apt update
ls /var/lib/apt/lists/codeberg.org_api_packages_tuxling_*_Packages* > /dev/null 2>&1 || { echo "tuxling not reachable"; exit 1; }
ls /var/lib/apt/lists/repo.mobian.org_*_Packages* > /dev/null 2>&1 || { echo "Mobian not reachable"; exit 1; }
# tuxling builds for the phone (arm64), but its packages of architecture all are offered everywhere: on another
# architecture they could need libraries tuxling does not build there (libkirigami-data without its libkirigami6).
# Its versions win for what it builds for this architecture and for architecture-independent packages of sources
# that have no binaries for it in Debian or Mobian; the rest of tuxling only where nothing else has the package.
A=$(dpkg --print-architecture)
lists() { for f in /var/lib/apt/lists/*_binary-"$1"_Packages*; do
	case $f in *codeberg.org_api_packages_tuxling_*) [ "$2" = tuxling ] && echo "$f" ;; *) [ "$2" = other ] && echo "$f" ;; esac
done; }
sources() { for f in "$@"; do /usr/lib/apt/apt-helper cat-file "$f"; done \
	| awk '/^Package:/ {p = $2; s = $2} /^Source:/ {s = $2} /^$/ {if (p) print p, s; p = ""} END {if (p) print p, s}'; }
sources $(lists "$A" tuxling) > /tmp/tuxling-arch
sources $(lists all tuxling) > /tmp/tuxling-all
sources $(lists "$A" other) | cut -d' ' -f2 | sort -u > /tmp/other-sources
pin=$({ cut -d' ' -f1 /tmp/tuxling-arch
	cut -d' ' -f2 /tmp/tuxling-arch | sort -u > /tmp/tuxling-sources
	while read -r p s; do
		grep -qxF "$s" /tmp/tuxling-sources || ! grep -qxF "$s" /tmp/other-sources || continue
		echo "$p"
	done < /tmp/tuxling-all; } | sort -u | tr '\n' ' ')
{
	[ -z "$pin" ] || printf '%s\n' "Package: $pin" 'Pin: origin codeberg.org' 'Pin-Priority: 1001' ''
	printf '%s\n' 'Package: *' 'Pin: origin codeberg.org' 'Pin-Priority: 100'
} > /etc/apt/preferences.d/tuxling
echo "tuxling first for $(echo $pin | wc -w) packages"
apt dist-upgrade -y --allow-downgrades --no-install-recommends
apt install -y --no-install-recommends build-essential dpkg-dev fakeroot cargo git curl xz-utils
if [ -n "${SCCACHE_DIR:-}" ]; then
	# CMakeLists.txt turns the cache on when SCCACHE_DIR is set (C++, Rust and the C of crates)
	apt install -y --no-install-recommends sccache
	export SCCACHE_CACHE_SIZE=${SCCACHE_CACHE_SIZE:-3G}
	log "compiler cache: $(du -sh /sccache | cut -f1) in /sccache, limit $SCCACHE_CACHE_SIZE"
fi

log "vendoring crates and WebRTC sources"
cd /b/sigmo
# crates with local fixes (core/patches) into core/third_party, before cargo resolves anything
core/patches/prepare.sh
core/webrtc/fetch.sh /webrtc/sources
# The tree may come from a cache: it goes into the source package only as pinned.
core/webrtc/fetch.sh --verify /webrtc/sources
cp -a /webrtc/sources core/third_party/webrtc
echo "WebRTC sources: $(du -sm core/third_party/webrtc | cut -f1) MB"
export CARGO_HOME=/cargo CARGO_TERM_COLOR=never
CXX=$(awk '/^\[\[package\]\]/ {n = ""} /^name = / {n = $3}
	/^version = / && n == "\"cxx\"" {gsub(/"/, "", $3); print $3; exit}' core/Cargo.lock)
[ -n "$CXX" ] || { echo "cxx is not in core/Cargo.lock"; exit 1; }
SUM=$(curl -fsS --retry 3 https://index.crates.io/cx/xb/cxxbridge-cmd | grep -F "\"vers\":\"$CXX\"" \
	| sed -n 's/.*"cksum":"\([0-9a-f]\{64\}\)".*/\1/p')
[ -n "$SUM" ] || { echo "cxxbridge-cmd $CXX is not in the crates.io index"; exit 1; }
mkdir -p /tmp/cxxbridge
curl -fsS --retry 3 -o /tmp/cxxbridge.crate "https://static.crates.io/crates/cxxbridge-cmd/cxxbridge-cmd-$CXX.crate"
echo "$SUM  /tmp/cxxbridge.crate" | sha256sum -c --status || { echo "cxxbridge-cmd $CXX does not match the index"; exit 1; }
tar -xzf /tmp/cxxbridge.crate -C /tmp/cxxbridge --no-same-owner
K=/tmp/cxxbridge/cxxbridge-cmd-$CXX
[ -f "$K/Cargo.lock" ] || { echo "cxxbridge-cmd $CXX has no Cargo.lock"; exit 1; }
# cubeb-sys builds its PulseAudio backend with a cargo of its own (manifests named Cargo.toml.in). Its Cargo.lock
# is stale, so that cargo resolves again, offline against vendor/: vendor what a fresh resolution takes.
P=/tmp/cubeb-pulse
cp -a core/third_party/cubeb-sys/libcubeb/src/cubeb-pulse-rs "$P"
find "$P" -name Cargo.toml.in -execdir mv Cargo.toml.in Cargo.toml \;
cargo generate-lockfile --manifest-path "$P/Cargo.toml" 2>> /b/vendor.log || { tail -40 /b/vendor.log; exit 1; }
cargo vendor --locked --manifest-path core/Cargo.toml --sync "$K/Cargo.toml" --sync "$P/Cargo.toml" vendor \
	> /tmp/vendor.toml 2> /b/vendor.log || { tail -40 /b/vendor.log; exit 1; }
grep -q '^\[source.vendored-sources\]' /tmp/vendor.toml || { echo "cargo vendor wrote no configuration"; exit 1; }
# cxxbridge-cmd itself is not vendored (only its dependencies): add it as a registry crate
Z=vendor/cxxbridge-cmd
[ ! -e "$Z" ] || Z=vendor/cxxbridge-cmd-$CXX
[ ! -e "$Z" ] || { echo "$Z exists already"; exit 1; }
cp -a "$K" "$Z"
printf '{"files":{},"package":"%s"}\n' "$SUM" > "$Z/.cargo-checksum.json"
mkdir .cargo
{
	echo "# Written by debian/build.sh: every crate comes from vendor/, so the build needs no network."
	echo "# Also covers \"cargo install cxxbridge-cmd --version $CXX --locked\" run by corrosion_add_cxxbridge."
	echo
	cat /tmp/vendor.toml
} > .cargo/config.toml
echo "$(find vendor -mindepth 1 -maxdepth 1 -type d | wc -l) crates in vendor/ ($(du -sm vendor | cut -f1) MB)"
# keep only what a later vendoring needs again: downloaded crates and git databases
rm -rf /cargo/registry/src /cargo/git/checkouts
unset CARGO_HOME

log "build dependencies"
apt build-dep -y --arch-only --no-install-recommends ./
for b in $(/usr/lib/apt/apt-helper cat-file /var/lib/apt/lists/codeberg.org_api_packages_tuxling_*_Packages* \
		| sed -n 's/^Package: //p' | sort -u); do
	dpkg-query -W -f '${db:Status-Abbrev} ${Package} ${Version}\n' "$b" 2> /dev/null | awk '$1 == "ii" {print "  from tuxling:", $2, $3}'
done

log "dpkg-buildpackage"
export DEB_BUILD_OPTIONS="nocheck noautodbgsym parallel=${PARALLEL:-$(nproc)}"
t0=$(date +%s)
dpkg-buildpackage --build=source,any -us -uc > /b/build.log 2>&1 || {
	tail -100 /b/build.log; gzip -9n < /b/build.log > /out/build-failed.log.gz; echo "whole log: build-failed.log.gz"; exit 1; }
echo "built in $(( ($(date +%s) - t0) / 60 )) min"
# Wall time of the WebRTC build from its ninja log (start and end of each step in ms)
awk '!/^#/ { if (s == "" || $1 < s) s = $1; if ($2 > e) e = $2; n++ }
	END { if (n) printf "libwebrtc: %d steps in %d s\n", n, (e - s) / 1000 }' obj-*/core/webrtc/src/out/release/.ninja_log
if [ -n "${SCCACHE_DIR:-}" ]; then
	sccache --show-stats | grep -E '^(Compile requests|Cache hits|Cache misses|Non-cacheable calls|Cache size)' || true
	sccache --stop-server > /dev/null 2>&1 || true
fi
if grep -E '^ +(Updating (crates\.io|git)|Downloading crates|Downloaded )' /b/build.log; then
	echo "cargo used the network during the build"; exit 1
fi

log "install and start"
cd /b
DEB=sigmo_${V}_$(dpkg --print-architecture).deb
apt install -y --no-install-recommends "./$DEB"
if ldd /usr/bin/sigmo | grep 'not found'; then echo "unresolved libraries"; exit 1; fi
L=$(ls /usr/lib/*/sigmo/libsigmo_calls.so)
if nm -D --defined-only "$L" | grep -v ' T sigmo_calls_'; then echo "$L exports more than its interface"; exit 1; fi
echo "$L: $(du -k "$L" | cut -f1) KiB"
mkdir -p /tmp/rt && chmod 700 /tmp/rt
QT_QPA_PLATFORM=offscreen XDG_RUNTIME_DIR=/tmp/rt sigmo --version
QT_QPA_PLATFORM=offscreen XDG_RUNTIME_DIR=/tmp/rt sigmo --help > /tmp/help.txt 2>&1 || { cat /tmp/help.txt; exit 1; }
grep -q -- '--demo' /tmp/help.txt || { cat /tmp/help.txt; echo "sigmo --help without the options"; exit 1; }

cp sigmo_$V*.deb sigmo_$V.dsc sigmo_$V.tar.* sigmo_$V*.buildinfo /out/
gzip -9n < build.log > /out/sigmo_${V}_build.log.gz
EOF

mkdir -p "$CH"
SC=$W/sccache
CACHE_OPTS=()
if [ -n "${SIGMO_SCCACHE_DIR:-}" ]; then
	mkdir -p "$SIGMO_SCCACHE_DIR"
	SC=$(cd "$SIGMO_SCCACHE_DIR" && pwd)
	CACHE_OPTS=(-e SCCACHE_DIR=/sccache -e SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-}")
fi
mkdir -p "$SC"
WS=$W/webrtc
if [ -n "${SIGMO_WEBRTC_SOURCES:-}" ]; then
	mkdir -p "$SIGMO_WEBRTC_SOURCES"
	WS=$(cd "$SIGMO_WEBRTC_SOURCES" && pwd)
fi
mkdir -p "$WS"
# shellcheck disable=SC2086
docker run --rm ${DOCKER_RUN_OPTS:-} --platform "linux/$ARCH" -e V="$V" -e SUITE="$SUITE" -e PARALLEL="${PARALLEL:-}" -e HUID="$(id -u)" -e HGID="$(id -g)" \
	"${CACHE_OPTS[@]}" -v "$W:/b" -v "$OUT:/out" -v "$CH:/cargo" -v "$SC:/sccache" -v "$WS:/webrtc" "$IMAGE" sh /b/inner.sh

cd "$OUT"
deb=sigmo_${V}_$ARCH.deb
[ -f "$deb" ] || fail "no $deb"
dpkg-deb -x "$deb" "$W/deb"
for f in usr/bin/sigmo usr/share/applications/org.sigmo.Sigmo.desktop usr/share/dbus-1/services/org.sigmo.Sigmo.service \
	etc/xdg/autostart/org.sigmo.Sigmo.desktop usr/share/knotifications6/sigmo.notifyrc \
	usr/share/icons/hicolor/scalable/apps/org.sigmo.Sigmo.svg usr/share/locale/de/LC_MESSAGES/sigmo.mo \
	usr/share/doc/sigmo/vendor-licenses.gz; do
	[ -f "$W/deb/$f" ] || fail "$deb: /$f is missing"
done
ls "$W"/deb/usr/lib/*/sigmo/libsigmo_calls.so > /dev/null 2>&1 || fail "$deb: libsigmo_calls.so is missing"
echo "$deb: $(du -k "$deb" | cut -f1) KiB, Installed-Size $(dpkg-deb -f "$deb" Installed-Size) KiB"
dpkg-deb -f "$deb" Depends
sha256sum -- sigmo_"$V"* > SHA256SUMS."$V"
cp SHA256SUMS."$V" SHA256SUMS
echo "version=$V" > VERSION
cat SHA256SUMS

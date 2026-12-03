#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# core/patches/prepare.sh: fetch the Rust sources that Sigmo builds with local changes, check them against pinned
# checksums and apply the patches in this directory. core/Cargo.toml points at the results in core/third_party/
# (not part of the repository): [patch] entries for libsqlite3-sys and cubeb-sys, the path dependency of
# sigmo-calls on RingRTC. Each is prepared again only when its revision or one of its patches changed.
# CMake calls this before the Rust crates are imported; debian/build.sh calls it before vendoring.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
dest=$here/../third_party
fail() { echo "prepare.sh: $*" >&2; exit 1; }

# Checksum over the files below the given paths (archives of git hosts are not byte-stable).
content_sum() {
	find "$@" -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum | cut -d' ' -f1
}

# prepare NAME REV URL PATCHES: when third_party/NAME is not prepared for REV and PATCHES, download URL into a fresh
# $work and run unpack_NAME (with _ for -), which checks and unpacks the archive into $work/out; then apply the
# patches to $work/out/NAME and move everything in $work/out into third_party/.
prepare() {
	name=$1 rev=$2 url=$3 patches=$4
	stamp="$rev $(cd "$here" && cat $patches | sha256sum | cut -d' ' -f1)"
	if [ -f "$dest/$name/.sigmo-prepared" ] && [ "$(cat "$dest/$name/.sigmo-prepared")" = "$stamp" ]; then
		return 0
	fi
	echo "prepare.sh: fetching $name $rev"
	work=$(mktemp -d)
	trap 'rm -rf "$work"' EXIT
	curl -fsSL --retry 3 -o "$work/archive" "$url" || fail "cannot download $url"
	mkdir "$work/out"
	"unpack_$(echo "$name" | tr - _)"
	for p in $patches; do
		patch -s -p1 -d "$work/out/$name" < "$here/$p" || fail "$p does not apply"
	done
	echo "$stamp" > "$work/out/$name/.sigmo-prepared"
	mkdir -p "$dest"
	for d in "$work"/out/*; do
		rm -rf "$dest/${d##*/}"
		mv "$d" "$dest/"
	done
	rm -rf "$work"
	trap - EXIT
	echo "prepare.sh: $name ready in $dest/$name"
}

# libsqlite3-sys of whisperfish/rusqlite (SQLCipher with a Rust crypto provider), the revision presage uses, and
# sqlcipher-crypto-provider, its path dependency
RUSQLITE=2a42b3354c9194700d08aa070f70a131a470e7dc
unpack_libsqlite3_sys() {
	tar -xzf "$work/archive" -C "$work"
	top=$work/rusqlite-$RUSQLITE
	sum=$(cd "$top" && content_sum libsqlite3-sys sqlcipher-crypto-provider)
	[ "$sum" = 2bac1e47b069665bf6eab4b7fb96997f9df49a56b868a8ae22d195af14408228 ] \
		|| fail "rusqlite $RUSQLITE does not match the pinned content ($sum)"
	mv "$top/libsqlite3-sys" "$top/sqlcipher-crypto-provider" "$work/out/"
}
prepare libsqlite3-sys $RUSQLITE https://codeload.github.com/whisperfish/rusqlite/tar.gz/$RUSQLITE \
	"libsqlite3-sys-c_char.patch"

# RingRTC at the release tag v2.77.0 (WebRTC 8037h, see core/webrtc/sources.txt), as a Rust library only, linked
# with the libwebrtc of core/webrtc and its system libraries; the sound server's default devices unless one is
# chosen, with Sigmo as application name; a tone instead of audio devices; rotated camera frames; the libsignal tag
# of presage instead of its own (see ringrtc-libsignal.patch); audio streams starting and stopping logged as info
RINGRTC=c7bb55a71a65e1711b7c76c31ec31c6f69ae96e3
unpack_ringrtc() {
	tar -xzf "$work/archive" -C "$work"
	top=$work/ringrtc-$RINGRTC
	sum=$(cd "$top" && content_sum .)
	[ "$sum" = 5fc781f9bdcd29b39950fdcf346dfc070231acb8588436cc9040d4dd4fca3f7b ] \
		|| fail "RingRTC $RINGRTC does not match the pinned content ($sum)"
	mv "$top" "$work/out/ringrtc"
}
prepare ringrtc $RINGRTC https://codeload.github.com/signalapp/ringrtc/tar.gz/$RINGRTC \
	"ringrtc-system-webrtc.patch ringrtc-default-audio-device.patch ringrtc-tone-audio.patch ringrtc-video-rotation.patch \
	ringrtc-libsignal.patch ringrtc-quiet-stream-state.patch"

# cubeb-sys (RingRTC's audio devices through cubeb's PulseAudio backend): voice streams with media.role "phone"
CUBEB_SYS=0.38.0
unpack_cubeb_sys() {
	echo "820cb70dc4e0fb2646c3bfcf254c3f46ff450db6bc29ddab59f048cf511c9c9f  $work/archive" | sha256sum -c --status \
		|| fail "cubeb-sys $CUBEB_SYS does not match the checksum of crates.io"
	tar -xzf "$work/archive" -C "$work"
	mv "$work/cubeb-sys-$CUBEB_SYS" "$work/out/cubeb-sys"
}
prepare cubeb-sys $CUBEB_SYS https://static.crates.io/crates/cubeb-sys/cubeb-sys-$CUBEB_SYS.crate \
	"cubeb-sys-media-role.patch"

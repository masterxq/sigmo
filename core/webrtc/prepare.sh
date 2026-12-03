#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# core/webrtc/prepare.sh SOURCES DEST RINGRTC: a buildable copy of the WebRTC sources fetched by fetch.sh in
# SOURCES, in DEST, for Debian's toolchain and libraries:
# - abseil, libvpx, libyuv, libsrtp2 (and jsoncpp) from the system through pkg-config shims, OpenSSL through
#   rtc_build_ssl=false; only Signal's Opus (with DRED), pffft and rnnoise stay bundled;
# - stubs for third-party BUILD.gn files that GN only reads for targets RingRTC does not build;
# - patches/build-clang21.patch: three flags Debian's clang 21 lacks, compiler-rt builtins only with Rust;
# - patches/webrtc.patch: two places that need libc++ and a missing order dependency;
# - ringrtc/rffi/api pointing at the C headers of the RingRTC sources in RINGRTC (as RingRTC's bin/env.sh does).
# Runs again only when one of its inputs changed (then DEST is replaced, including a build directory inside).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
src=$(realpath "${1:?fetched sources}")
dest=$(realpath -m "${2:?destination}")
ringrtc=$(realpath "${3:?RingRTC sources}")
fail() { echo "prepare.sh: $*" >&2; exit 1; }

[ -f "$src/.sigmo-fetched" ] || fail "$src is not a tree from fetch.sh"
[ -d "$ringrtc/src/rust/src/webrtc_include" ] || fail "$ringrtc has no src/rust/src/webrtc_include"
# Headers of the system libraries when they are outside the default search path (a local sysroot), else empty;
# abseil (no .pc of its own for absl_include_config) and libyuv (no .pc at all) are looked up there.
sys_inc=$(pkg-config --variable=includedir absl_base) || fail "pkg-config does not know absl_base"
[ "$sys_inc" != /usr/include ] || sys_inc=
[ -f "${sys_inc:-/usr/include}/libyuv.h" ] || fail "libyuv.h not found (libyuv-dev missing?)"

stamp=$({
	cat "$src/.sigmo-fetched" "$here/prepare.sh" "$here/absl_shims.py" "$here"/patches/*.patch
	pkg-config --modversion absl_base vpx libsrtp2
	echo "$sys_inc $ringrtc"
} | sha256sum | cut -d' ' -f1)
[ -f "$dest/.sigmo-prepared" ] && [ "$(cat "$dest/.sigmo-prepared")" = "$stamp" ] && exit 0

echo "prepare.sh: preparing WebRTC sources in $dest"
rm -rf "$dest.tmp"
mkdir -p "$(dirname "$dest")"
cp -a --reflink=auto "$src" "$dest.tmp"
cd "$dest.tmp"
rm .sigmo-fetched

inc_dirs() { if [ -n "$1" ]; then echo "[ \"$1\" ]"; else echo "[]"; fi; }

# libvpx and jsoncpp: Chromium's unbundle shims (vpx_ext_ratectrl.h is missing in the one of libvpx)
python3 build/linux/unbundle/replace_gn_files.py --system-libraries libvpx jsoncpp
sed -i 's|"vpx/vpx_encoder.h",|"vpx/vpx_encoder.h",\n    "vpx/vpx_ext_ratectrl.h",|' third_party/libvpx/BUILD.gn

# abseil: a shim for every target; the sources must not be seen next to the system headers
python3 "$here/absl_shims.py" .
find third_party/abseil-cpp/absl -type f \( -name '*.h' -o -name '*.cc' -o -name '*.inc' \) -delete
# Every WebRTC target gets absl_include_config: the system headers instead of the bundled ones
python3 - third_party/abseil-cpp/BUILD.gn "$(inc_dirs "$sys_inc")" <<'PY'
import sys
path, dirs = sys.argv[1:]
text = open(path).read()
old = 'config("absl_include_config") {\n  include_dirs = [ "." ]\n}'
if old not in text:
    sys.exit('prepare.sh: absl_include_config not found')
open(path, 'w').write(text.replace(old, 'config("absl_include_config") {\n  include_dirs = %s\n}' % dirs))
PY

# libyuv: Debian ships no libyuv.pc
mkdir -p third_party/libyuv
cat > third_party/libyuv/BUILD.gn <<GN
# System libyuv (core/webrtc/prepare.sh)
import("//build/shim_headers.gni")
config("libyuv_config") {
  include_dirs = $(inc_dirs "$sys_inc")
  libs = [ "yuv" ]
}
shim_headers("libyuv_shim") {
  root_path = "include"
  headers = [ "libyuv.h", "libyuv/basic_types.h", "libyuv/compare.h", "libyuv/convert.h",
    "libyuv/convert_argb.h", "libyuv/convert_from.h", "libyuv/convert_from_argb.h", "libyuv/cpu_id.h",
    "libyuv/planar_functions.h", "libyuv/rotate.h", "libyuv/rotate_argb.h", "libyuv/row.h",
    "libyuv/scale.h", "libyuv/scale_argb.h", "libyuv/scale_uv.h", "libyuv/version.h", "libyuv/video_common.h" ]
}
source_set("libyuv") {
  deps = [ ":libyuv_shim" ]
  public_configs = [ ":libyuv_config" ]
}
GN

# libsrtp: system libsrtp2 (Debian builds it with NSS as crypto backend)
mkdir -p third_party/libsrtp
cat > third_party/libsrtp/options.gni <<'GN'
declare_args() {
  libsrtp_build_boringssl = false
  libsrtp_ssl_root = ""
}
GN
cat > third_party/libsrtp/BUILD.gn <<'GN'
# System libsrtp2 (core/webrtc/prepare.sh)
import("//build/config/linux/pkg_config.gni")
import("//build/shim_headers.gni")
pkg_config("system_libsrtp") {
  packages = [ "libsrtp2" ]
}
shim_headers("libsrtp_shim") {
  root_path = "include"
  prefix = "srtp2/"
  headers = [ "srtp.h" ]
}
source_set("libsrtp") {
  deps = [ ":libsrtp_shim" ]
  public_configs = [ ":system_libsrtp" ]
}
GN

# GN reads these BUILD files for targets that are not built (tests, AV1, tracing): empty groups instead
stub() {
	local dir=$1
	shift
	mkdir -p "$dir"
	{
		echo "# Stub: referenced, but not built for RingRTC (core/webrtc/prepare.sh)"
		for t in "$@"; do echo "group(\"$t\") {}"; done
	} > "$dir/BUILD.gn"
}
stub third_party/perfetto/include/perfetto/tracing tracing
mkdir -p third_party/perfetto/gn
echo 'config("public_config") {}' > third_party/perfetto/gn/BUILD.gn
stub third_party/libaom libaom
stub third_party/dav1d dav1d
stub third_party/catapult/tracing convert_chart_json

# Written by gclient elsewhere (gclient_gn_args_file in DEPS)
cat > build/config/gclient_args.gni <<'GN'
# Generated from 'DEPS'
generate_location_tags = true
android_ndk_version = "2@30.0.15729638"
GN

patch -s -p1 -d build < "$here/patches/build-clang21.patch" || fail "build-clang21.patch does not apply"
patch -s -p1 < "$here/patches/webrtc.patch" || fail "webrtc.patch does not apply"
ln -sfn "$ringrtc/src/rust/src/webrtc_include" ringrtc/rffi/api

echo "$stamp" > .sigmo-prepared
cd /
rm -rf "$dest"
mv "$dest.tmp" "$dest"
echo "prepare.sh: done"

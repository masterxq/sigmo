#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# core/patches/prepare.sh: fetch the crates that Sigmo builds with local fixes, check them against a content
# checksum and apply the patches in this directory. core/Cargo.toml points [patch] entries at the results in
# core/third_party/ (not part of the repository). Runs again only when the pinned revision or a patch changes.
# CMake calls this before the Rust crates are imported; debian/build.sh calls it before vendoring.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
dest=$here/../third_party

# libsqlite3-sys of whisperfish/rusqlite (SQLCipher with a Rust crypto provider), the revision presage uses
REV=2a42b3354c9194700d08aa070f70a131a470e7dc
# Checksum over libsqlite3-sys/ and sqlcipher-crypto-provider/ (its path dependency), see below.
CONTENT=2bac1e47b069665bf6eab4b7fb96997f9df49a56b868a8ae22d195af14408228
URL=https://codeload.github.com/whisperfish/rusqlite/tar.gz/$REV
PATCHES="libsqlite3-sys-c_char.patch"

stamp="$REV $(cd "$here" && cat $PATCHES | sha256sum | cut -d' ' -f1)"
target=$dest/libsqlite3-sys
if [ -f "$target/.sigmo-prepared" ] && [ "$(cat "$target/.sigmo-prepared")" = "$stamp" ]; then
	exit 0
fi

fail() { echo "prepare.sh: $*" >&2; exit 1; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

echo "prepare.sh: fetching libsqlite3-sys $REV"
if [ -n "${SIGMO_RUSQLITE_TARBALL:-}" ]; then
	cp "$SIGMO_RUSQLITE_TARBALL" "$work/src.tar.gz"
else
	curl -fsSL --retry 3 -o "$work/src.tar.gz" "$URL" || fail "cannot download $URL (set SIGMO_RUSQLITE_TARBALL for offline builds)"
fi
tar -xzf "$work/src.tar.gz" -C "$work"
top=$work/rusqlite-$REV
src=$top/libsqlite3-sys
[ -d "$src" ] && [ -d "$top/sqlcipher-crypto-provider" ] || fail "archive lacks libsqlite3-sys or sqlcipher-crypto-provider"
sum=$(cd "$top" && find libsqlite3-sys sqlcipher-crypto-provider -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum \
	| sha256sum | cut -d' ' -f1)
[ "$sum" = "$CONTENT" ] || fail "libsqlite3-sys $REV does not match the pinned content ($sum)"

for p in $PATCHES; do
	patch -s -p1 -d "$src" < "$here/$p" || fail "$p does not apply"
done

mkdir -p "$dest"
rm -rf "$target" "$dest/sqlcipher-crypto-provider"
mv "$top/sqlcipher-crypto-provider" "$dest/"
mv "$src" "$target"
echo "$stamp" > "$target/.sigmo-prepared"
echo "prepare.sh: libsqlite3-sys ready in $target"

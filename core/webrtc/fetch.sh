#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# core/webrtc/fetch.sh DEST: the sources of Signal's WebRTC fork for RingRTC at the revisions of sources.txt, in
# DEST, without gclient or depot_tools: shallow git fetches by commit (third_party and tools only in part), the
# Opus DNN weights checked against their SHA-256, no .git directories and no PyTorch sources of the weights. The
# result is checked against CONTENT, a checksum over every file and symlink of the tree, and is not changed later
# (prepare.sh copies it). Does nothing when DEST was fetched for the same sources.txt, sparse lists and CONTENT
# already. "fetch.sh --verify DEST" only checks an existing tree against CONTENT (a tree from a cache). Needs git,
# curl, tar, sha256sum and flock.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# Checksum over the tree as content_sum below computes it.
CONTENT=c2d1a5bff7ce8df089c883a2e8f8133df278a3ddeeb862f8172ce8c4ebd86752

fail() { echo "fetch.sh: $*" >&2; exit 1; }

# Every file with its SHA-256 and every symlink with its target, sorted by path.
content_sum() {
	(cd "$1" && {
		find . -type f ! -name .sigmo-fetched -print0 | LC_ALL=C sort -z | xargs -0 -r sha256sum
		find . -type l -printf '%p -> %l\n' | LC_ALL=C sort
	} | sha256sum | cut -d' ' -f1)
}

if [ "${1:-}" = --verify ]; then
	dest=${2:?destination directory}
	sum=$(content_sum "$dest")
	[ "$sum" = "$CONTENT" ] || fail "$dest does not match the pinned content ($sum)"
	exit 0
fi
dest=${1:?destination directory}
# Everything that decides what is fetched.
stamp=$( (cd "$here" && cat sources.txt ./*.sparse; echo "$CONTENT") | sha256sum | cut -d' ' -f1)
fetched() { [ -f "$dest/.sigmo-fetched" ] && [ "$(cat "$dest/.sigmo-fetched")" = "$stamp" ]; }
fetched && exit 0

mkdir -p "$(dirname "$dest")"
exec 9> "$dest.lock"
flock 9
fetched && exit 0
# A tree of other sources or sparse lists has other content; one that matches CONTENT is the pinned tree.
if [ -f "$dest/.sigmo-fetched" ] && [ "$(content_sum "$dest")" = "$CONTENT" ]; then
	echo "$stamp" > "$dest/.sigmo-fetched"
	exit 0
fi

work=$(mktemp -d "$dest.tmp.XXXXXX")
trap 'rm -rf "$work"' EXIT
echo "fetch.sh: fetching WebRTC sources into $dest"
grep -v '^[[:space:]]*\(#\|$\)' "$here/sources.txt" | while read -r path kind url rev sparse; do
	d=$work/$path
	case $kind in
	git)
		mkdir -p "$d"
		git -C "$d" init -q
		filter=
		if [ -n "$sparse" ]; then
			git -C "$d" sparse-checkout set --no-cone --stdin < "$here/$sparse"
			filter=--filter=blob:none
		fi
		git -C "$d" fetch -q --depth 1 $filter "$url" "$rev" || fail "cannot fetch $url $rev"
		git -C "$d" -c advice.detachedHead=false checkout -q FETCH_HEAD
		[ "$(git -C "$d" rev-parse HEAD)" = "$rev" ] || fail "$url: got another commit than $rev"
		rm -rf "$d/.git"
		;;
	tarball)
		f=$work/download.tar.gz
		curl -fsSL --retry 3 -o "$f" "$url" || fail "cannot download $url"
		echo "$rev  $f" | sha256sum -c --status || fail "$url does not match its SHA-256"
		tar -xzf "$f" -C "$d" --no-same-owner --exclude='*.pth'
		rm "$f"
		;;
	*) fail "unknown kind $kind in sources.txt" ;;
	esac
	echo "  $path: $(du -sh "$d" | cut -f1)"
done

sum=$(content_sum "$work")
[ "$sum" = "$CONTENT" ] || fail "the fetched tree does not match the pinned content ($sum)"
echo "$stamp" > "$work/.sigmo-fetched"
rm -rf "$dest"
mv "$work" "$dest"
trap - EXIT
echo "fetch.sh: WebRTC sources ready ($(du -sh "$dest" | cut -f1))"

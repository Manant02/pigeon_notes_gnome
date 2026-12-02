#!/bin/bash
# Builds the app and packs it as dist/pigeon-notes-0.1.<n>-x86_64.tar.gz, n being the commit count
# (or PIGEON_BUILD). The archive holds bin/ and share/ under a top folder, as install.sh and the
# app's updater expect. Prints the archive's path.
set -euo pipefail
cd "$(dirname "$0")/.."
build=${PIGEON_BUILD:-$(git rev-list --count HEAD)}
version="0.1.$build"
PIGEON_BUILD=$build cargo build --release --locked -p pigeon-notes >&2
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
root=$stage/pigeon-notes
id=ch.antoinette.PigeonNotes
install -Dm755 target/release/pigeon-notes "$root/bin/pigeon-notes"
install -Dm644 "data/$id.desktop" "$root/share/applications/$id.desktop"
install -Dm644 "data/$id.svg" "$root/share/icons/hicolor/scalable/apps/$id.svg"
install -Dm644 "data/$id.metainfo.xml" "$root/share/metainfo/$id.metainfo.xml"
mkdir -p dist
archive="dist/pigeon-notes-$version-x86_64.tar.gz"
tar -C "$stage" -czf "$archive" pigeon-notes
echo "$archive"

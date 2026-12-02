#!/bin/bash
# Installs the newest Pigeon Notes for the current user, under ~/.local (no root needed). From
# then on the app keeps itself up to date. Run it again to reinstall.
#
#   wget -qO- https://raw.githubusercontent.com/Manant02/pigeon_notes_gnome/main/install.sh | bash
set -euo pipefail
releases="${PIGEON_RELEASES_URL:-https://api.github.com/repos/Manant02/pigeon_notes_gnome/releases?per_page=20}"
prefix="${PIGEON_PREFIX:-$HOME/.local}"
fetch() { if command -v curl >/dev/null; then curl -fsSL "$1"; else wget -qO- "$1"; fi; }

# The newest published build with a Linux archive and GitHub's checksum of it.
read -r url sha < <(fetch "$releases" | python3 -c '
import json, sys
best = None
for r in json.load(sys.stdin):
    tag = r.get("tag_name", "")
    if r.get("draft") or r.get("prerelease") or not tag.startswith("build-") or not tag[6:].isdigit():
        continue
    for a in r.get("assets", []):
        name, digest = a["name"], a.get("digest") or ""
        if name.startswith("pigeon-notes-") and name.endswith("-x86_64.tar.gz") and digest.startswith("sha256:"):
            if best is None or int(tag[6:]) > best[0]:
                best = (int(tag[6:]), a["browser_download_url"], digest[7:])
if best is None:
    sys.exit("No build of Pigeon Notes found on GitHub.")
print(best[1], best[2])
')

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fetch "$url" > "$tmp/app.tar.gz"
echo "$sha  $tmp/app.tar.gz" | sha256sum --check --quiet
tar -C "$tmp" -xzf "$tmp/app.tar.gz"

install -Dm755 "$tmp/pigeon-notes/bin/pigeon-notes" "$prefix/bin/pigeon-notes"
(cd "$tmp/pigeon-notes/share" && find . -type f) | while read -r f; do
    install -Dm644 "$tmp/pigeon-notes/share/$f" "$prefix/share/$f"
done
# ~/.local/bin is only on the PATH after logging in again once it exists.
sed -i "s|^Exec=.*|Exec=$prefix/bin/pigeon-notes|" "$prefix/share/applications/ch.antoinette.PigeonNotes.desktop"
update-desktop-database "$prefix/share/applications" 2>/dev/null || true

name=$(basename "$url" -x86_64.tar.gz)
echo "Installed ${name/pigeon-notes-/Pigeon Notes }. Start it from the app grid; it updates itself from now on."

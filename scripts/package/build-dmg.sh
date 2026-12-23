#!/usr/bin/env bash
# Build PhoeCord.app and the .dmg with cargo-packager, and still end with a working .dmg when the
# Finder window styling fails.
# cargo-packager (create-dmg) lays the .dmg window out (background, icon positions) by driving
# Finder with osascript. That needs a logged-in desktop session and the "Automation" permission; from
# a background job, ssh, a launchd agent or a Claude/CI shell it fails, stops the whole build and
# leaves a half-made `rw.*.dmg` and a mounted volume behind. This script cleans up after such a
# failure and builds again with `CI=true`, which makes create-dmg skip the Finder step
# (`--skip-jenkins`): the .dmg is complete and opens, only its window has no background picture.
# Usage: bash scripts/package/build-dmg.sh [extra cargo-packager args]   (run on macOS)
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
out="$root/target/packages"

clean() {
  # Volumes left mounted by a failed run, then the unfinished image.
  for vol in /Volumes/PhoeCord*; do
    [ -d "$vol" ] && hdiutil detach "$vol" -force -quiet || true
  done
  rm -f "$out"/rw.*.dmg
}

pack() {
  (cd "$root/crates/phoecord-installer-gui" && cargo packager --release -f app -f dmg "$@")
}

clean
if pack "$@"; then
  echo "dmg: built with the styled Finder window"
else
  echo "dmg: the Finder window styling failed; building again without it" >&2
  clean
  CI=true pack "$@"
  echo "dmg: built without the Finder window styling (no background picture)"
fi

dmg="$(ls "$out"/*.dmg 2>/dev/null | head -n1 || true)"
[ -n "$dmg" ] || { echo "dmg: no .dmg in $out" >&2; exit 1; }
hdiutil verify "$dmg" -quiet
echo "dmg: $dmg is valid"

#!/usr/bin/env bash
# Ad-hoc sign PhoeCord.app made by `cargo packager` and put the signed copy into the .dmg.
# cargo-packager leaves the bundle without a valid signature, which macOS reports as "PhoeCord is
# damaged and can't be opened". An ad-hoc signature (no certificate) makes it the ordinary
# "unidentified developer" case, with Open Anyway in Privacy & Security.
# The .dmg is converted to read-write, its app replaced, and converted back. On CI (`CI=true`)
# cargo-packager builds the .dmg without driving Finder, so the volume has no window layout: this
# script puts the saved one in (the background picture and the `.DS_Store` with the icon positions
# and the window size, `assets/installer/dmg-DS_Store`). A .dmg that already has a layout keeps it. Run on macOS after `cargo packager`, before name-files.sh.
# Usage: bash scripts/package/sign-macos.sh [dir]   (default: target/packages)
set -euo pipefail
cd "${1:-target/packages}"
app=PhoeCord.app
[ -d "$app" ] || { echo "no $app in $PWD" >&2; exit 1; }

codesign --force --deep --sign - "$app"
codesign --verify --deep --strict --verbose=2 "$app"

art="$OLDPWD/crates/phoecord-installer-gui/assets/installer"
[ -d "$art" ] || art="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../crates/phoecord-installer-gui/assets/installer" && pwd)"

shopt -s nullglob
for dmg in *.dmg; do
  rw="rw-$$.dmg"
  mnt="$(mktemp -d)"
  hdiutil convert "$dmg" -format UDRW -o "$rw" -quiet
  hdiutil attach "$rw" -mountpoint "$mnt" -nobrowse -noverify -quiet
  rm -rf "$mnt/$app"
  ditto "$app" "$mnt/$app"
  if [ ! -f "$mnt/.DS_Store" ]; then
    mkdir -p "$mnt/.background"
    cp "$art/dmg-background.png" "$mnt/.background/dmg-background.png"
    cp "$art/dmg-DS_Store" "$mnt/.DS_Store"
    chflags hidden "$mnt/.background" "$mnt/.DS_Store"
    echo "gave $dmg its window layout from the saved template"
  fi
  codesign --verify --deep --strict --verbose=2 "$mnt/$app"
  sync
  hdiutil detach "$mnt" -quiet
  rm -f "$dmg"
  hdiutil convert "$rw" -format UDZO -o "$dmg" -quiet
  rm -f "$rw"
  echo "re-signed app in $dmg"
done

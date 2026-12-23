#!/usr/bin/env bash
# Builds phoecord-<tag>-windows-x86_64.zip: the Windows binaries without an installer.
# Used by package.yml (windows runner) and by PhoeCord Portable's launcher, which unpacks the zip
# into its `app\` folder and matches the asset name `^phoecord-.*-windows-x86_64\.zip$`.
#
# Usage: scripts/package/windows-zip.sh <tag> <out-dir> [<release-dir>]
#   <tag>          the release tag, e.g. v1.0.3 (a dev build uses dev-<sha>)
#   <out-dir>      where the .zip is written
#   <release-dir>  where phoecord.exe, phoecord-installer.exe and phoecord_loader.dll are (default: target/release)
#
# The zip has NO top-level folder (unpack it straight into the target folder) and the same layout
# as an installed PhoeCord, so `phoecord.exe` finds the loader the same way (`loader::default_source`):
#   phoecord.exe
#   phoecord-installer.exe the settings window; beside phoecord.exe it finds it and, with a
#                          portable.txt next to or above it, runs on the portable folders only
#   loader\version.dll     the loader, built as phoecord_loader.dll; never beside phoecord.exe,
#                          where the DLL search order would load it into PhoeCord's own programs
#   LICENSE, NOTICE, TERMS.md, TERMS.ru.md, LICENSES\...
set -euo pipefail

tag=${1:?usage: windows-zip.sh <tag> <out-dir> [<release-dir>]}
out=${2:?usage: windows-zip.sh <tag> <out-dir> [<release-dir>]}
rel=${3:-target/release}
name="phoecord-$tag-windows-x86_64.zip"

# A working Python (on Windows `python3` can be the Microsoft Store stub, which fails).
py=
for c in python3 python py; do
  if command -v "$c" >/dev/null && "$c" -c 'import zipfile' >/dev/null 2>&1; then py=$c; break; fi
done
[ -n "$py" ] || { echo "no working python" >&2; exit 1; }

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cp "$rel/phoecord.exe" "$stage/"
cp "$rel/phoecord-installer.exe" "$stage/"
mkdir "$stage/loader"
cp "$rel/phoecord_loader.dll" "$stage/loader/version.dll"
for f in LICENSE NOTICE TERMS.md TERMS.ru.md; do
  if [ -f "$f" ]; then cp "$f" "$stage/"; fi
done
if [ -d LICENSES ]; then cp -R LICENSES "$stage/"; fi

mkdir -p "$out"
out=$(cd "$out" && pwd)
rm -f "$out/$name"
if command -v 7z >/dev/null; then
  (cd "$stage" && 7z a -tzip "$out/$name" . > /dev/null)
else
  "$py" - "$stage" "$out/$name" <<'PY'
import os, sys, zipfile
src, dst = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as z:
    for root, _, files in os.walk(src):
        for f in sorted(files):
            p = os.path.join(root, f)
            z.write(p, os.path.relpath(p, src).replace(os.sep, "/"))
PY
fi

# The launcher needs these three at fixed places; fail the release build if they are not there.
"$py" - "$out/$name" <<'PY'
import sys, zipfile
names = zipfile.ZipFile(sys.argv[1]).namelist()
for need in ("phoecord.exe", "phoecord-installer.exe", "loader/version.dll"):
    if need not in names:
        sys.exit(f"::error::{need} is not in {sys.argv[1]}")
if "version.dll" in names:
    sys.exit("::error::version.dll beside phoecord.exe")
print("\n".join(sorted(names)))
PY
echo "wrote $out/$name"

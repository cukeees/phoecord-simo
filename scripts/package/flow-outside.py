#!/usr/bin/env python3
"""Flow is a download of its own: checks that nothing of it is inside PhoeCord's other files.

    python -I scripts/package/flow-outside.py <folder with the release's files>

The folder holds phoecord-flow-<version>.zip and everything else of the release. The others are
unpacked with 7-Zip (the NSIS setup and packages inside packages too), and every file in them is
searched for Flow's files, pieces of them, their hashes, and winws2's options. release.yml runs it
before a release is made; anything found stops the release.
"""

import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
PINNED = json.loads((ROOT / "packaging/flow/flow.json").read_text(encoding="utf-8"))["files"]
# The light voice step sends some of the same packets from the loader itself: these files, a few KB of
# data that is no program, may be in the loader and nowhere else.
LIGHT = {hashlib.sha256(p.read_bytes()).hexdigest() for p in (ROOT / "crates/phoecord-loader/assets/voice-flow").glob("*.bin")}
LOADERS = {"version.dll", "libphoecord_loader.so", "libphoecord_loader.dylib"}
# The word WinDivert alone is not looked for: the setup's tab names it to the user before anything is
# downloaded, and NOTICE credits it. In flow.json or in the third-party programs, never needed by PhoeCord's own.
WORDS = ["--lua-desync", "--wf-raw", "--filter-applist", "zapret-lib", "zapret-antidpi", "WinDivert.dll", "WinDivert64", "cygwin1.dll"]
ARCHIVES = (".exe", ".zip", ".gz", ".tgz", ".tar", ".deb", ".rpm", ".dmg", ".7z", ".cpio", ".zst", ".xz", ".nsis")
# What PhoeCord's packages hold for sure: found, or the unpacking did not work and proves nothing.
INSIDE = {"setup.exe": "phoecord.exe", "windows-x86_64.zip": "phoecord.exe"}


def fail(why):
    sys.exit(f"::error::flow-outside: {why}")


def needles(flow):
    """What to look for: a name for each, and its bytes."""
    out = {}
    for w in WORDS:
        out[f"the text {w}"] = w.encode()
        out[f"the text {w} (UTF-16)"] = w.encode("utf-16-le")
    with zipfile.ZipFile(flow) as z:
        for f in PINNED:
            data = z.read(f["name"])
            out[f"the hash of {f['name']}"] = f["sha256"].encode()
            out[f"the hash of {f['name']} (bytes)"] = bytes.fromhex(f["sha256"])
            # Pieces that are not padding, from all over the file.
            step = max(len(data) // 16, 1)
            for at in range(0, len(data), step):
                piece = data[at : at + 64]
                if len(piece) == 64 and len(set(piece)) > 24:
                    out[f"a piece of {f['name']} at {at}"] = piece
    return out


def unpack(path, to, depth=0):
    """Every file in `path`, and in the archives in it."""
    to.mkdir(parents=True)
    done = subprocess.run(["7z", "x", "-y", "-bd", f"-o{to}", str(path)], capture_output=True)
    if done.returncode > 1:
        return
    for i, f in enumerate(sorted(p for p in to.rglob("*") if p.is_file() and not p.is_symlink())):
        yield f
        if depth < 4 and (f.suffix.lower() in ARCHIVES or not f.suffix):
            yield from unpack(f, to.parent / f"{to.name}-{depth}-{i}", depth + 1)


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    if not shutil.which("7z"):
        fail("7z is not installed")
    files = sorted(p for p in Path(sys.argv[1]).rglob("*") if p.is_file())
    flows = [p for p in files if p.name.startswith("phoecord-flow-")]
    if len(flows) != 1:
        fail(f"{len(flows)} phoecord-flow-*.zip")
    look = needles(flows[0])
    hashes = {f["sha256"]: f["name"] for f in PINNED}
    names = {f["name"].lower() for f in PINNED} | {"phoecord-flow.exe"}
    shared = {f["name"] for f in PINNED if f["sha256"] in LIGHT}
    bad = 0
    for i, package in enumerate(p for p in files if p != flows[0]):
        with tempfile.TemporaryDirectory() as tmp:
            seen, held, light = 0, set(), set()
            for f in [package, *unpack(package, Path(tmp) / str(i))]:
                data = f.read_bytes()
                seen += 1
                held.add(f.name.lower())
                found = [what for what, b in look.items() if b in data]
                if f.name.lower() in LOADERS or f.name == ".rdata":
                    ours = {w for w in found if any(w.startswith(f"a piece of {n} ") for n in shared)}
                    light |= {w.split()[3] for w in ours}
                    found = [w for w in found if w not in ours]
                if f.name.lower() in names:
                    found.append("its name")
                if (h := hashlib.sha256(data).hexdigest()) in hashes:
                    found.append(f"it is {hashes[h]}")
                for what in found:
                    print(f"::error::{package.name}: {f.name}: {what}")
                    bad += 1
            for end, want in INSIDE.items():
                if package.name.endswith(end) and want not in held:
                    fail(f"{package.name} could not be unpacked: no {want} in it")
            also = f"; the light voice step's packets in the loader: {', '.join(sorted(light))}" if light else ""
            print(f"{package.name}: {seen} files searched{also}")
    if bad:
        fail(f"{bad} traces of Flow outside its own package")
    print(f"nothing of Flow outside {flows[0].name} ({flows[0].stat().st_size} bytes; {len(look)} marks looked for)")


main()

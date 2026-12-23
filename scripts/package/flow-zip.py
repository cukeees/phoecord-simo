#!/usr/bin/env python3
"""Builds phoecord-flow-<version>.zip: PhoeCord Flow for Windows (docs/BYPASS.md).

    python -I scripts/package/flow-zip.py <phoecord-flow.exe> <out-dir> [--test-key]

The third-party files are not in this repository: they are downloaded from the commits and releases
pinned in packaging/flow/flow.json and checked by SHA-256 (scripts/gen_flow.py --fetch). A file that
is gone or was changed upstream stops the build. Nothing downloaded is run.

The zip is plain deflate, as small as 7-Zip makes it: every antivirus can look into it.
phoecord_flow::package::unpack accepts exactly this layout: files at the top, licences in licenses/.
"""

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
FLOW = ROOT / "packaging" / "flow"


def fail(why):
    sys.exit(f"::error::flow-zip: {why}")


def main():
    args = sys.argv[1:]
    test = "--test-key" in args
    args = [a for a in args if a != "--test-key"]
    if len(args) != 2:
        sys.exit(__doc__)
    exe, out = Path(args[0]), Path(args[1])
    manifest = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    version = re.search(r'\[workspace\.package\][^\[]*?^version *= *"([^"]+)"', manifest, re.M | re.S)[1]

    code = exe.read_bytes()
    lines = (ROOT / "crates/phoecord-installer/update-key-2.pub").read_text().split("\n")
    key = lines[1].strip()
    test_key = (ROOT / "crates/phoecord-flow/test-key.pub").read_text().split("\n")[1].strip()
    if (test_key if test else key).encode() not in code:
        fail(f"{exe} does not check packages with {'the test' if test else 'the release'} key")
    if not test and test_key.encode() in code:
        fail(f"{exe} is a test build: it accepts the test key")
    if version.encode() not in code:
        fail(f"{exe} is not version {version}")
    # It is started elevated from the user's folder: no DLL that Windows itself does not have.
    if re.search(rb"(?i)vcruntime\d+(_\d)?\.dll|msvcp\d+\.dll", code):
        fail(f"{exe} needs the Visual C++ runtime: build with RUSTFLAGS=-C target-feature=+crt-static")

    with tempfile.TemporaryDirectory() as tmp:
        stage = Path(tmp) / "stage"
        done = subprocess.run([sys.executable, "-I", str(ROOT / "scripts/gen_flow.py"), "--fetch", str(stage)])
        if done.returncode:
            fail("the third-party files could not be fetched")
        shutil.copy(exe, stage / "phoecord-flow.exe")
        shutil.copy(FLOW / "THIRD-PARTY.txt", stage)
        shutil.copytree(FLOW / "licenses", stage / "licenses")
        shutil.copy(ROOT / "LICENSE", stage / "licenses" / "PhoeCord-GPL-3.0.txt")

        notices = (FLOW / "THIRD-PARTY.txt").read_text(encoding="utf-8")
        for name in re.findall(r"licenses/[\w.-]+\.txt", notices):
            if not (stage / name).is_file():
                fail(f"THIRD-PARTY.txt names {name}, which is not there")

        out.mkdir(parents=True, exist_ok=True)
        path = out / f"phoecord-flow-{version}.zip"
        path.unlink(missing_ok=True)
        # One date for all: the same input gives the same zip.
        when = time.mktime((2026, 1, 1, 0, 0, 0, 0, 0, -1))
        for f in stage.rglob("*"):
            os.utime(f, (when, when))
        # Files by name: a folder would get an entry of its own.
        names = sorted(p.relative_to(stage).as_posix() for p in stage.rglob("*") if p.is_file())
        done = subprocess.run(
            ["7z", "a", "-tzip", "-mm=Deflate", "-mx=9", "-mfb=258", "-mpass=15", "-mtc=off", "-bd", str(path.resolve()), *names],
            cwd=stage,
            stdout=subprocess.DEVNULL,
        )
        if done.returncode:
            fail("7z could not write the zip")

    with zipfile.ZipFile(path) as z:
        for f in json.loads((FLOW / "flow.json").read_text(encoding="utf-8"))["files"]:
            if hashlib.sha256(z.read(f["name"])).hexdigest() != f["sha256"]:
                fail(f"{f['name']} in the zip is not the pinned file")
        print("\n".join(f"{i.file_size:>9} {i.compress_size:>9}  {i.filename}" for i in z.infolist()))
    print(f"wrote {path} ({path.stat().st_size} bytes)")


main()

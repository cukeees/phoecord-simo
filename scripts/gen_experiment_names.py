#!/usr/bin/env python3
"""Reads Discord experiment names out of a client executable (the Experiments page, P.22).

A server assignment names an experiment only by `murmur3_32(name)`; the names themselves are
string literals of the client, stored back to back, so a name's end is not marked. A name is
taken when its length is found (a `(pointer, length)` pair in the data, or a length loaded beside
the instruction that takes its address), and every name whose hash a recorded READY holds is
taken whatever its length looks like.

    python scripts/gen_experiment_names.py path/to/Discord.exe tests/fixtures/*/READY.json

Rewrites crates/phoecord-plugins/src/experiment_names.txt, keeping the names already there.
"""

import bisect
import json
import mmap
import pathlib
import re
import struct
import sys

OUT = pathlib.Path(__file__).resolve().parents[1] / "crates/phoecord-plugins/src/experiment_names.txt"
START = re.compile(rb"20(?:1[89]|2[0-9])-(?:0[1-9]|1[0-2])[-_](?=[a-z0-9])")
RUN = re.compile(rb"[a-z0-9_\-]{1,100}")
NAME = re.compile(rb"[a-z0-9_\-]*[a-z0-9]")
TAILS = (b"external", b"internal", b"users", b"premium", b"use")


def murmur3(data: bytes) -> int:
    def mix(k):
        k = (k * 0xCC9E2D51) & 0xFFFFFFFF
        k = ((k << 15) | (k >> 17)) & 0xFFFFFFFF
        return (k * 0x1B873593) & 0xFFFFFFFF

    h, n = 0, len(data)
    for i in range(0, n & ~3, 4):
        h ^= mix(struct.unpack_from("<I", data, i)[0])
        h = ((h << 13) | (h >> 19)) & 0xFFFFFFFF
        h = (h * 5 + 0xE6546B64) & 0xFFFFFFFF
    if n & 3:
        h ^= mix(int.from_bytes(data[n & ~3 :], "little"))
    h ^= n
    h ^= h >> 16
    h = (h * 0x85EBCA6B) & 0xFFFFFFFF
    h ^= h >> 13
    h = (h * 0xC2B2AE35) & 0xFFFFFFFF
    return h ^ (h >> 16)


def known_hashes(paths):
    hashes = set()
    for path in paths:
        d = json.load(open(path, encoding="utf-8"))
        d = d.get("d", d)
        for key in ("experiments", "guild_experiments"):
            hashes |= {e[0] for e in d.get(key, [])}
        for kind in d.get("apex_experiments", {}).get("assignments", {}).values():
            for unit in kind.values():
                hashes |= {a[0] for a in unit["assignments"]}
    return hashes


def sections(m):
    pe = struct.unpack_from("<I", m, 0x3C)[0]
    count = struct.unpack_from("<H", m, pe + 6)[0]
    optional = struct.unpack_from("<H", m, pe + 20)[0]
    base = struct.unpack_from("<Q", m, pe + 48)[0]
    out = []
    for i in range(count):
        o = pe + 24 + optional + 40 * i
        _, va, size, raw = struct.unpack_from("<IIII", m, o + 8)
        out.append((bytes(m[o : o + 8]).rstrip(b"\0"), base + va, raw, size))
    return out


def lengths(m, secs, starts):
    found = {}
    for name, _, raw, size in secs:
        if name in (b".rdata", b".data"):
            words = memoryview(m)[raw : raw + size // 8 * 8].cast("Q")
            for i in range(len(words) - 1):
                if words[i] in starts and 8 <= words[i + 1] <= 100:
                    found.setdefault(words[i], set()).add(words[i + 1])
            words.release()
    va, raw, size = next((v, r, s) for n, v, r, s in secs if n == b".text")
    code = m[raw : raw + size]
    # lea reg, [rip + name], with a `mov` of an immediate length close by.
    for lea in re.finditer(rb"[\x48\x4c]\x8d[\x05\x0d\x15\x1d\x25\x2d\x35\x3d]", code):
        i = lea.start()
        if i + 7 > len(code):
            break
        target = va + i + 7 + struct.unpack_from("<i", code, i + 3)[0]
        if target not in starts:
            continue
        near = code[max(0, i - 24) : i + 48]
        for k in range(len(near) - 8):
            if 0xB8 <= near[k] <= 0xBF:
                at = k + 1
            elif near[k : k + 2] == b"\x48\xc7":
                at = k + 3
            elif near[k : k + 2] == b"\xc7\x44":
                at = k + 4
            else:
                continue
            n = struct.unpack_from("<I", near, at)[0]
            if 8 <= n <= 100:
                found.setdefault(target, set()).add(n)
    return found


def main():
    exe, fixtures = sys.argv[1], sys.argv[2:]
    with open(exe, "rb") as f:
        m = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
    secs = sections(m)
    starts = {}
    for match in START.finditer(m):
        off = match.start()
        for _, va, raw, size in secs:
            if raw <= off < raw + size:
                starts[va + off - raw] = off
                break
    by_length = lengths(m, secs, starts)
    hashes = known_hashes(fixtures)
    ordered = sorted(starts.values())
    verified, guessed = set(), set()
    for va, off in starts.items():
        run = RUN.match(m, off).group()
        for n in range(8, len(run) + 1):
            if murmur3(run[:n]) in hashes:
                verified.add(run[:n])
        i = bisect.bisect_right(ordered, off)
        end = min(len(run), ordered[i] - off if i < len(ordered) else len(run))
        fits = [n for n in by_length.get(va, ()) if n <= end and NAME.fullmatch(run[:n])]
        if fits:
            guessed.add(run[: max(fits)])
    # A guess that only extends or cuts short a verified name is a wrong length.
    guessed = {
        g for g in guessed if not any(g.startswith(v) or v.startswith(g) for v in verified)
    }
    # A name followed by a variant's population (`...external`) is the same name run on.
    all_names = verified | guessed
    guessed = {
        g
        for g in guessed
        if not any(g.endswith(t) and g[: -len(t)] in all_names for t in TAILS)
    }
    old = set(OUT.read_bytes().split()) if OUT.exists() else set()
    names = sorted(old | verified | guessed)
    OUT.write_bytes(b"".join(n + b"\n" for n in names))
    print(f"{len(names)} names ({len(verified)} verified by hash) in {OUT}")


if __name__ == "__main__":
    main()

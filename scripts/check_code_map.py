#!/usr/bin/env python3
"""Check docs/CODE_MAP.md against the repository.

Section 3 has one `### `crate`` heading per crate; the paths in the first column of its tables are
relative to `crates/<crate>/`, to `crates/` or to the repository. The check fails when

- a `.rs` file under a crate's `src/` is named in no row (a row may cover several files
  with a glob, `src/table/*.rs`, or with braces, `src/{a,b}.rs`);
- a path in a first column (sections 1, 3, 4 and 5) does not exist;
- the same first column stands in a table of one crate twice.

Usage: python -I scripts/check_code_map.py
Exit code 1 and a list of problems when a check fails. Not run by CI or scripts/check.sh yet.
"""

import posixpath
import re
import subprocess
import sys
from fnmatch import fnmatchcase
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MAP = ROOT / "docs" / "CODE_MAP.md"
CODE = re.compile(r"`([^`]+)`")
PATH = re.compile(r"^[\w.{},*/@+-]+$")


def braces(path):
    """`src/{a,b}.rs` -> [`src/a.rs`, `src/b.rs`]."""
    m = re.search(r"\{([^{}]*)\}", path)
    if not m:
        return [path]
    return [p for part in m[1].split(",") for p in braces(path[: m.start()] + part.strip() + path[m.end() :])]


def matches(path, pattern):
    """Whether the file `path` is `pattern`, fits its `*`s, or lies in the folder it names."""
    if pattern.endswith("/"):
        return path.startswith(pattern)
    a, b = path.split("/"), pattern.split("/")
    if b[-1] == "**":
        return len(a) >= len(b) and all(fnmatchcase(x, y) for x, y in zip(a, b[:-1]))
    return len(a) == len(b) and all(fnmatchcase(x, y) for x, y in zip(a, b))


def rows(text):
    """(line number, section number, crate or None, first column) of every table row."""
    section, crate = "", None
    for n, line in enumerate(text.splitlines(), 1):
        if m := re.match(r"## (\d+)\.", line):
            section, crate = m[1], None
        elif m := re.match(r"### `([^`]+)`", line):
            crate = m[1]
        elif line.startswith("| ") and not line.startswith("| Path") and not line.startswith("| File"):
            yield n, section, crate, line[2:].split(" | ")[0].strip()


def main():
    files = subprocess.run(
        ["git", "ls-files", "-co", "--exclude-standard"], cwd=ROOT, capture_output=True, text=True, check=True
    ).stdout.splitlines()
    files = [f for f in files if (ROOT / f).is_file()]
    problems, named, seen = [], [], {}
    for n, section, crate, first in rows(MAP.read_text(encoding="utf-8")):
        if section not in ("1", "3", "4", "5"):
            continue
        if crate and (old := seen.setdefault((crate, first), n)) != n:
            problems.append(f"CODE_MAP.md:{n}: the same first column as line {old}: {first}")
        for code in CODE.findall(first):
            if not PATH.match(code) or ("/" not in code and "." not in code):
                continue
            for path in braces(code):
                bases = [f"crates/{crate}/", "crates/", ""] if crate else [""]
                full = [posixpath.normpath(b + path) + "/" * path.endswith("/") for b in bases]
                if crate:
                    named.extend(full)
                if "/" in path and not any(matches(f, p) or f.startswith(p + "/") for p in full for f in files):
                    problems.append(f"CODE_MAP.md:{n}: no such file: {path}")
    for f in files:
        m = re.match(r"crates/([^/]+)/src/.*\.rs$", f)
        if m and not any(matches(f, p) for p in named):
            problems.append(f"no row for {f}")
    for p in problems:
        print(p)
    if not problems:
        print("docs/CODE_MAP.md: every source file has a row, every path exists")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())

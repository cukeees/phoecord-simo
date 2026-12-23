#!/usr/bin/env python3
"""Check that every English message has a Russian counterpart with the same variables.

For every crates/*/i18n/en/*.ftl, the matching crates/*/i18n/ru/<same name> must contain
every message (and term) id of the English file, and each one must use exactly the same
set of `{ $variables }`. Ids that exist only in `ru` are reported as warnings.

Other translations (`pl`, `es`, `tr`, ...) may be partial: a missing message falls back to English. Their
files must still have an English source, and every message they do have must exist in English
with the same set of `{ $variables }`.

Plugin bundles (`crates/phoecord-plugins/i18n/<lang>/<plugin id>.ftl`, behind `Host::t`) get two
more checks: a translated file without an `en` source is an error, and every bundle must be listed
in `I18N` in `crates/phoecord-plugins/src/lib.rs`, or the plugin would never see its strings.

Usage: python -I scripts/check_i18n.py
Exit code 1 and a list of problems when a check fails.
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ID_RE = re.compile(r"^(-?[A-Za-z][A-Za-z0-9_-]*)[ \t]*=(.*)$")
VAR_RE = re.compile(r"\$([A-Za-z][A-Za-z0-9_-]*)")


def parse(text):
    """Return {id: set(variables)} for the messages and terms of one .ftl file."""
    entries = {}
    current = None
    for line in text.splitlines():
        if line.startswith("#"):
            current = None
            continue
        m = ID_RE.match(line)
        if m:
            current = m.group(1)
            entries[current] = set(VAR_RE.findall(m.group(2)))
        elif current is not None and line[:1] in (" ", "\t"):
            entries[current] |= set(VAR_RE.findall(line))
        elif not line.strip():
            continue
        else:
            current = None
    return entries


def fmt(names):
    return "{ " + ", ".join("$" + n for n in sorted(names)) + " }" if names else "no variables"


def check_plugin_bundles(errors):
    """Plugin bundles: no orphan `ru` files, and every file is registered in `I18N`."""
    base = ROOT / "crates" / "phoecord-plugins"
    lib = base / "src" / "lib.rs"
    text = lib.read_text(encoding="utf-8") if lib.is_file() else ""
    registered = set(re.findall(r'include_str!\("\.\./i18n/([a-z]+)/([a-z0-9_]+)\.ftl"\)', text))
    found = set()
    for path in sorted((base / "i18n").glob("*/*.ftl")):
        lang, plugin = path.parent.name, path.stem
        found.add((lang, plugin))
        if lang != "en" and not (base / "i18n" / "en" / path.name).is_file():
            errors.append(
                f"{path.relative_to(ROOT).as_posix()}: no English source "
                f"crates/phoecord-plugins/i18n/en/{path.name}"
            )
        if (lang, plugin) not in registered:
            errors.append(
                f"{path.relative_to(ROOT).as_posix()}: not listed in `I18N` in "
                "crates/phoecord-plugins/src/lib.rs"
            )
    for lang, plugin in sorted(registered - found):
        errors.append(f"crates/phoecord-plugins/src/lib.rs: `I18N` lists missing file i18n/{lang}/{plugin}.ftl")


def check_partial_translations(errors, warnings):
    """Translations other than `ru`: no file without an English source, no unknown message,
    and the same variables as English for every message they translate."""
    for path in sorted(ROOT.glob("crates/*/i18n/*/*.ftl")):
        lang = path.parent.name
        if lang in ("en", "ru"):
            continue
        rel = path.relative_to(ROOT).as_posix()
        en_path = path.parent.parent / "en" / path.name
        if not en_path.is_file():
            errors.append(f"{rel}: no English source {en_path.relative_to(ROOT).as_posix()}")
            continue
        en = parse(en_path.read_text(encoding="utf-8"))
        tr = parse(path.read_text(encoding="utf-8"))
        for key, names in tr.items():
            if key not in en:
                warnings.append(f"{rel}: `{key}` has no English source")
            elif names != en[key]:
                errors.append(f"{rel}: `{key}` uses {fmt(names)}, but English uses {fmt(en[key])}")


def main():
    errors, warnings, checked = [], [], 0
    for en_path in sorted(ROOT.glob("crates/*/i18n/en/*.ftl")):
        ru_path = en_path.parent.parent / "ru" / en_path.name
        rel_en = en_path.relative_to(ROOT).as_posix()
        rel_ru = ru_path.relative_to(ROOT).as_posix()
        checked += 1
        if not ru_path.is_file():
            errors.append(f"{rel_ru}: file is missing (English source: {rel_en})")
            continue
        en = parse(en_path.read_text(encoding="utf-8"))
        ru = parse(ru_path.read_text(encoding="utf-8"))
        for key in en:
            if key not in ru:
                errors.append(f"{rel_ru}: missing message `{key}`")
            elif en[key] != ru[key]:
                errors.append(
                    f"{rel_ru}: `{key}` uses {fmt(ru[key])}, but {rel_en} uses {fmt(en[key])}"
                )
        for key in ru:
            if key not in en:
                warnings.append(f"{rel_ru}: `{key}` has no English source in {rel_en}")

    check_partial_translations(errors, warnings)
    check_plugin_bundles(errors)

    for w in warnings:
        print(f"warning: {w}")
    if errors:
        print(f"i18n check failed ({len(errors)} problem(s)):")
        for e in errors:
            print(f"  - {e}")
        return 1
    if checked == 0:
        print("i18n check failed: no crates/*/i18n/en/*.ftl files found")
        return 1
    print(f"i18n check passed ({checked} file(s))")
    return 0


if __name__ == "__main__":
    sys.exit(main())

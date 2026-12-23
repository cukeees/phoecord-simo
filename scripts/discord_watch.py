#!/usr/bin/env python3
"""Discord build watch (task 2.4.30), run every 30 minutes by `.github/workflows/discord-watch.yml`.

Asks Discord's own Phoenix manifest API for the newest Stable and Canary build of each platform
PhoeCord supports (Windows x64, Linux x64, macOS arm64), skips builds already checked (one file
per platform, arch and version in the `--checked` folder, which the workflow caches), and for a
new Windows or Linux build downloads Discord's package, checks its SHA-256 and unpacks the client
so the workflow can run `phoecord sigs` on it. macOS builds are only reported: `phoecord sigs`
reads no Mach-O yet.

    python scripts/discord_watch.py new --checked DIR --work DIR [--recheck SPEC]
        # JSON list of builds to check; SPEC: all, a version, a channel or a platform
    python scripts/discord_watch.py report SIGS_OUTPUT VERSION CHANNELS [--platform NAME]
        # issue title, title prefix and body
    python scripts/discord_watch.py post --title T [--desc D] [--url U] [--kind missed|ok|info]
        # one GitHub-style embed to the DISCORD_BUILDS_WEBHOOK URL
    python scripts/discord_watch.py bump VERSION CHANNEL    # rewrites signatures/discord.json

Standard library only, apart from `brotli` for the package (`pip install brotli`).
"""

import argparse
import hashlib
import io
import json
import os
import re
import sys
import tarfile
import urllib.request

API = (
    "https://discord.com/api/updates/distributions/phoenix/manifests/latest"
    "?channel={channel}&platform={platform}&arch={arch}"
)
# The releases PhoeCord supports (2.4.31); Development and PTB are not followed.
CHANNELS = ["stable", "canary"]
# (platform, arch, name, whether `phoecord sigs` can read it). macOS ships Apple Silicon only.
TARGETS = [
    ("win", "x64", "Windows", True),
    ("linux", "x64", "Linux", True),
    ("osx", "arm64", "macOS", False),
]
HOSTS = ("dl.discordapp.net", "dl2.discordapp.net")
AGENT = "PhoeCord-discord-watch"


def get(url, limit=None):
    req = urllib.request.Request(url, headers={"User-Agent": AGENT})
    with urllib.request.urlopen(req, timeout=600) as resp:
        return resp.read(limit) if limit else resp.read()


def allowed(url):
    m = re.match(r"^https://([a-z0-9.-]+)/", url)
    return bool(m) and any(m.group(1) == h or m.group(1).endswith("." + h) for h in HOSTS)


def latest(channel, platform="win", arch="x64"):
    """`(version, url, sha256)` of the newest build on `channel`, or `None`."""
    try:
        data = json.loads(get(API.format(channel=channel, platform=platform, arch=arch), 64 * 1024))
        full = data["full"]
        version = ".".join(str(p) for p in full["host_version"])
        url, sha = full["url"], full["package_sha256"].lower()
    except Exception as e:  # noqa: BLE001 - a channel without Phoenix answers 500
        print(f"{channel} {platform}/{arch}: no manifest ({e})", file=sys.stderr)
        return None
    if not allowed(url) or not re.fullmatch(r"[0-9a-f]{64}", sha):
        print(f"{channel} {platform}/{arch}: refused {url}", file=sys.stderr)
        return None
    return version, url, sha


def unpack_client(package, out_dir):
    """Writes the client binary `discord-packaging.json` names into `out_dir`; returns its path."""
    import brotli  # noqa: PLC0415 - only this command needs it

    tar = tarfile.open(fileobj=io.BytesIO(brotli.decompress(package)))
    files = {m.name: m for m in tar.getmembers() if m.isfile()}
    meta = json.loads(tar.extractfile(files["files/discord-packaging.json"]).read())
    name = meta["runtime_executable"]
    if "\\" in name or ".." in name or name.startswith("/"):
        raise ValueError(f"odd executable name {name!r}")
    data = tar.extractfile(files["files/" + name]).read()
    # Linux names a shell launcher (`exec "$(dirname "$0")/bin/discord-phoenix" "$@"`): follow it
    # to the binary it starts.
    m = re.search(rb'exec "\$\(dirname "\$0"\)/([^"$]+)"', data) if data.startswith(b"#!") else None
    if m:
        inner = m.group(1).decode()
        if "\\" in inner or ".." in inner:
            raise ValueError(f"odd launcher target {inner!r}")
        name = os.path.dirname(name) + "/" + inner if os.path.dirname(name) else inner
        data = tar.extractfile(files["files/" + name]).read()
    os.makedirs(out_dir, exist_ok=True)
    path = os.path.join(out_dir, os.path.basename(name))
    with open(path, "wb") as f:
        f.write(data)
    return path


def key_of(platform, arch, version):
    return f"{platform}-{arch}-{version}"


def records(checked):
    """The builds checked before that remember their package (`{key: record}`)."""
    out = {}
    for name in os.listdir(checked):
        try:
            rec = json.load(open(os.path.join(checked, name), encoding="utf-8"))
        except (ValueError, OSError):
            continue  # a bare marker from before 2026-12-15: Windows x64, no package kept
        if isinstance(rec, dict) and {"version", "platform", "arch", "url", "sha256"} <= rec.keys():
            out[name] = rec
    return out


def matches(spec, rec):
    """Whether a `--recheck` SPEC (all, a version, a channel or a platform) takes `rec`."""
    if not spec:
        return False
    spec = spec.strip().lower()
    names = {t[0]: t[2].lower() for t in TARGETS}
    return (
        spec == "all"
        or spec == rec["version"]
        or spec in rec["channels"]
        or spec in (rec["platform"], names.get(rec["platform"], ""))
    )


def cmd_new(args):
    os.makedirs(args.checked, exist_ok=True)
    seen = set(os.listdir(args.checked))
    by_key = {}
    for channel in CHANNELS:
        for platform, arch, name, sigs in TARGETS:
            got = latest(channel, platform, arch)
            if got is None:
                continue
            version, url, sha = got
            key = key_of(platform, arch, version)
            if key in by_key:
                by_key[key]["channels"].append(channel)
                continue
            old = key in seen or (platform == "win" and version in seen)
            rec = {"version": version, "channels": [channel], "platform": platform, "arch": arch,
                   "name": name, "sigs": sigs, "url": url, "sha256": sha, "recheck": False}
            if old and not matches(args.recheck, rec):
                print(f"{channel} {name}: {version} already checked", file=sys.stderr)
                continue
            rec["recheck"] = old
            by_key[key] = rec
    # A recheck also takes builds Discord no longer lists as newest, from their records.
    for key, rec in records(args.checked).items():
        if key in by_key or not matches(args.recheck, rec):
            continue
        rec = {**rec, "recheck": True, "name": rec.get("name") or rec["platform"],
               "sigs": rec.get("sigs", rec["platform"] != "osx")}
        by_key[key] = rec
    found = []
    for key, rec in by_key.items():
        rec["key"] = key
        if rec["sigs"]:
            try:
                package = get(rec["url"])
            except Exception as e:  # noqa: BLE001 - an old package Discord took down
                print(f"{key}: download failed ({e}), skipped", file=sys.stderr)
                continue
            if hashlib.sha256(package).hexdigest() != rec["sha256"]:
                print(f"{key}: hash mismatch, skipped", file=sys.stderr)
                continue
            rec["size"] = len(package)
            rec["exe"] = unpack_client(package, os.path.join(args.work, key))
        found.append(rec)
    json.dump(found, sys.stdout, indent=2)


def cmd_report(args):
    text = open(args.sigs, encoding="utf-8", errors="replace").read()
    # The total counts every locator, layout, plugin target, table name, view render and startup
    # check the loader needs; an older `phoecord sigs` prints only the locators' "Found N of M".
    m = re.search(r"^Total: (\d+) of (\d+)", text, re.M) or re.search(r"Found (\d+) of (\d+)", text)
    found, total = (int(m.group(1)), int(m.group(2))) if m else (0, 0)
    # What a build may do without is listed after the "Optional" line and missed there harmlessly.
    needed, _, optional = text.partition("\nOptional (")
    missed_re = r"^\s+\S.*\s(missed|не найден)"
    missed = [line.strip() for line in needed.splitlines() if re.match(missed_re, line)]
    optional_missed = [line.strip() for line in optional.splitlines() if re.match(missed_re, line)]
    # Windows keeps the title issues had before Linux and macOS were watched.
    where = "" if args.platform in ("", "Windows") else f" ({args.platform})"
    prefix = f"Discord build {args.version}{where}"
    title = f"{prefix}: {found}/{total} locators ({args.channels})"
    body = [
        f"`phoecord sigs` on Discord Phoenix **{args.version}** ({args.channels}, "
        f"{args.platform or 'Windows'}), found by the build watch "
        f"(`.github/workflows/discord-watch.yml`).",
        "",
        f"**{found} of {total}** needed locators, layouts, plugin targets and startup checks found.",
    ]
    if missed:
        body += ["", "Missed:", "", "```", *missed, "```"]
    if optional_missed:
        body += ["", "Optional, missed (a build may do without them; they fail nothing):", "",
                 "```", *optional_missed, "```"]
    body += [
        "",
        "What to do: RUNBOOK, \"A new Discord build\". A missed locator turns off only the "
        "feature it serves; `phoecord check` on the build says whether it starts with plugins. "
        "After a fix, run the watch by hand with `recheck` set to this version.",
    ]
    print(json.dumps({"title": title, "prefix": prefix, "body": "\n".join(body),
                      "found": found, "total": total, "missed": len(missed),
                      "all": found == total and total > 0}))


# The embed colours of GitHub's own Discord feed: orange for something to look at, green when
# every locator is found, grey for a build only reported.
COLORS = {"missed": 0xEB6420, "ok": 0x2DA44E, "info": 0x6E7681}
ACTIONS_ICON = "https://avatars.githubusercontent.com/in/15368?v=4"


def cmd_post(args):
    """One embed shaped like GitHub's own Discord feed, to the DISCORD_BUILDS_WEBHOOK URL."""
    url = os.environ.get("DISCORD_BUILDS_WEBHOOK", "").strip()
    if not url:
        print("no DISCORD_BUILDS_WEBHOOK, not posted", file=sys.stderr)
        return
    if not re.match(r"^https://(discord\.com|discordapp\.com)/api/webhooks/\d+/[\w-]+$", url):
        sys.exit("DISCORD_BUILDS_WEBHOOK is not a Discord webhook URL")
    embed = {
        "author": {"name": "github-actions[bot]", "icon_url": ACTIONS_ICON,
                   "url": "https://github.com/Nanda070/phoecord/actions/workflows/discord-watch.yml"},
        "title": f"[Nanda070/phoecord] {args.title}"[:256],
        "description": args.desc[:4000],
        "color": COLORS.get(args.kind, COLORS["info"]),
    }
    if args.url:
        embed["url"] = args.url
    data = json.dumps({"username": "GitHub Actions", "avatar_url": ACTIONS_ICON,
                       "embeds": [embed], "allowed_mentions": {"parse": []}}).encode()
    req = urllib.request.Request(url, data=data, method="POST",
                                 headers={"Content-Type": "application/json", "User-Agent": AGENT})
    with urllib.request.urlopen(req, timeout=60):
        pass


def size_of(url):
    req = urllib.request.Request(url, method="HEAD", headers={"User-Agent": AGENT})
    with urllib.request.urlopen(req, timeout=120) as resp:
        return int(resp.headers["Content-Length"])


def cmd_bump(args):
    """Points `signatures/discord.json` at `version` on `channel`, x64 and arm64 alike."""
    path = os.path.join(os.path.dirname(__file__), "..", "signatures", "discord.json")
    manifest = json.load(open(path, encoding="utf-8"))
    for key, arch in (("windows-x86_64", "x64"), ("windows-aarch64", "arm64")):
        url = API.format(channel=args.channel, platform="win", arch=arch)
        full = json.loads(get(url, 64 * 1024))["full"]
        version = ".".join(str(p) for p in full["host_version"])
        if version != args.version or not allowed(full["url"]):
            sys.exit(f"{arch}: Discord now lists {version} at {full['url']}")
        manifest["distros"][key] = {
            "version": version,
            "url": full["url"],
            "sha256": full["package_sha256"].lower(),
            "size": size_of(full["url"]),
        }
    manifest["desktop"]["windows"] = args.version
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(manifest, f, indent=2)
        f.write("\n")


def main():
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(dest="cmd", required=True)
    n = sub.add_parser("new")
    n.add_argument("--checked", required=True)
    n.add_argument("--work", required=True)
    n.add_argument("--recheck", default="")
    r = sub.add_parser("report")
    r.add_argument("sigs")
    r.add_argument("version")
    r.add_argument("channels")
    r.add_argument("--platform", default="Windows")
    po = sub.add_parser("post")
    po.add_argument("--title", required=True)
    po.add_argument("--desc", default="")
    po.add_argument("--url", default="")
    po.add_argument("--kind", choices=sorted(COLORS), default="info")
    b = sub.add_parser("bump")
    b.add_argument("version")
    b.add_argument("channel")
    args = p.parse_args()
    {"new": cmd_new, "report": cmd_report, "post": cmd_post, "bump": cmd_bump}[args.cmd](args)


if __name__ == "__main__":
    main()

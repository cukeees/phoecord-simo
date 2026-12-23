#!/usr/bin/env python3
"""Flow's strategies, cut down to Discord, from a pinned commit of Flowseal's repository.

    python -I scripts/gen_flow.py                 rewrite packaging/flow/{flow.json,hosts.txt,filter.txt}
    python -I scripts/gen_flow.py --check         exit 1 when they are not what this script makes
    python -I scripts/gen_flow.py --fetch <dir>   download the third-party files flow.json pins into
                                                  <dir>, each checked by its SHA-256 (the release build)

To move to a newer Flowseal: set COMMIT, raise REVISION, run it, read the diff, run the "Flow"
workflow. A strategy that uses something this script does not know stops it.

Nothing that is downloaded is ever run here. Every failure exits non-zero.
"""

import hashlib
import io
import ipaddress
import json
import re
import sys
import time
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "packaging" / "flow"

# Raise it with every change to the service, the filter, the strategies or the third-party files:
# an installed Flow with a lower number is offered an update (docs/BYPASS.md).
REVISION = 1
COMMIT = "25e5ea9d7ac0938bbfbce8e13537cb15f14d227e"  # 2026-12-18: 2.0.0 and three commits, zapret2 v1.0.9
RAW = f"https://raw.githubusercontent.com/Flowseal/zapret-discord-youtube/{COMMIT}/"
# WinDivert from its author's own release: the driver is the very file Flowseal ships; the DLL there
# is another build of the same version, whose exact source nobody names.
WINDIVERT = "https://github.com/basil00/WinDivert/releases/download/v2.2.2/WinDivert-2.2.2-A.zip"
WINDIVERT_SHA256 = "63cb41763bb4b20f600b6de04e991a9c2be73279e317d4d82f237b150c5f3f15"

# What works with Turkish providers. TR1, TR3 and TR4 are SplitWire-Turkey's presets for winws2 (MIT,
# commit 42417b7d, presets2.txt), TR2 is erdometo/zapret-turkey-configs (MIT).
TURKEY = {
    # Turk Telekom, Superonline, Kablonet, Turkcell and Vodafone mobile.
    "TR1": ["multidisorder:pos=2:seqovl=1"],
    # Superonline.
    "TR2": ["multidisorder:pos=2,midsld:seqovl=1"],
    # Vodafone.
    "TR3": ["multisplit:blob=fake_default_tls:ip_ttl=5:pos=2:nodrop:repeats=1"],
    # Turk Telekom mobile.
    "TR4": ["fake:blob=0x00000000:ip_ttl=5:repeats=1"],
}

# The order to try them in, for no country in particular: first what is reported most (TR1 for five
# of seven Turkish providers; ALT and ALT11 far ahead in Flowseal's Discord and 2.0.0 threads,
# October to December 2026, then SIMPLE FAKE), then one of each kind of method before a second one
# of the same kind. Beyond the first four this is a guess.
ORDER = """
TR1, ALT11, ALT, TR3, GENERAL, SIMPLE FAKE, TR4, FAKE TLS AUTO, TR2, ALT12, ALT4, ALT13,
FAKE TLS AUTO ALT3, ALT14, ALT3, FAKE TLS AUTO ALT, ALT7, ALT10, ALT9, FAKE TLS AUTO ALT2, ALT2, ALT6,
SIMPLE FAKE ALT, ALT8, FAKE TLS AUTO ALT4, SIMPLE FAKE ALT2
""".replace("\n", " ").strip().split(", ")
# Not taken: ALT5 changes the SYN, before the host is known, so it goes by address; EXP needs the
# whole voice stream, not only its first packets.

# The programs whose connections are changed: PhoeCord's proxy, Discord and Discord's updater.
PROGRAMS = "phoecord.exe,Discord.exe,DiscordPTB.exe,DiscordCanary.exe,DiscordDevelopment.exe,Update.exe"
TLS_PORTS = [443, 2053, 2083, 2087, 2096, 8443]
VOICE_PORTS = [(19294, 19344), (50000, 50100)]
VOICE_FAKE = "ACTIVE_DISCORD"
KNOWN_METHODS = {"fake", "multisplit", "multidisorder", "fakedsplit", "hostfakesplit"}
BUILT_IN_BLOBS = {"fake_default_tls"}

# Where Discord's servers are. The driver hands winws2 nothing that goes elsewhere.
NETS = {
    # https://www.cloudflare.com/ips-v4 and -v6: sign-in, the gateway, the CDN, some voice servers.
    "Cloudflare": """173.245.48.0/20 103.21.244.0/22 103.22.200.0/22 103.31.4.0/22 141.101.64.0/18
        108.162.192.0/18 190.93.240.0/20 188.114.96.0/20 197.234.240.0/22 198.41.128.0/17
        162.158.0.0/15 104.16.0.0/13 104.24.0.0/14 172.64.0.0/13 131.0.72.0/22
        2400:cb00::/32 2606:4700::/32 2803:f800::/32 2405:b500::/32 2405:8100::/32 2a06:98c0::/29
        2c0f:f248::/32""",
    # Discord's own network, and Google Cloud's and other blocks its voice servers are in.
    "voice servers": "66.22.192.0/18 138.128.136.0/21 5.200.14.128/25 34.0.0.0/14 35.192.0.0/11",
    # storage.googleapis.com: attachments are uploaded to a bucket there.
    "Google's front ends (uploads)": """64.233.160.0/19 66.102.0.0/20 72.14.192.0/18 74.125.0.0/16
        108.177.0.0/17 142.250.0.0/15 172.217.0.0/16 172.253.0.0/16 173.194.0.0/16 192.178.0.0/15
        209.85.128.0/17 216.58.192.0/19 216.239.32.0/19
        2404:6800::/32 2607:f8b0::/32 2800:3f0::/32 2a00:1450::/32""",
}


def fail(why):
    sys.exit(f"::error::gen_flow: {why}")


def get(url):
    for wait in (2, 8, None):
        try:
            req = urllib.request.Request(url, headers={"User-Agent": "flow-build"})
            with urllib.request.urlopen(req, timeout=120) as r:
                return r.read()
        except OSError as e:
            if wait is None or getattr(e, "code", 0) == 404:
                fail(f"{url}: {e}")
            time.sleep(wait)


def upstream(path):
    return get(RAW + urllib.request.quote(path))


def sha(data):
    return hashlib.sha256(data).hexdigest()


# --- the strategies -------------------------------------------------------------------------------


def profiles(bat):
    """The options before the first profile, and the profiles by name."""
    line = bat[bat.index("winws2.exe") :].replace("^", " ").replace("\n", " ").replace('winws2.exe"', "", 1)
    args = [w.replace('"', "") for w in re.findall(r'(?:[^\s"]|"[^"]*")+', line)]
    groups, cur = [], []
    for a in args + ["--new"]:
        if a == "--new":
            groups.append(cur)
            cur = []
        else:
            cur.append(a)
    named = {}
    for g in groups:
        name = next((a[len("--name=") :] for a in g if a.startswith("--name=")), None)
        if name:
            named[name] = g
    return groups[0], named


def check_step(name, value, blobs):
    method, *opts = value.split(":")
    if method not in KNOWN_METHODS:
        fail(f"{name}: unknown method {method}")
    for o in opts:
        if not re.fullmatch(r"[A-Za-z0-9_.,=+-]+", o):
            fail(f"{name}: odd option {o}")
        key, _, v = o.partition("=")
        if key in ("blob", "seqovl_pattern", "pattern") and not v.startswith("0x"):
            blobs.add(v)
    return f"--lua-desync={value}"


def desync(name, profile, wanted, blobs):
    """The steps of `profile` for the payload `wanted`."""
    out, payload = [], None
    for a in profile:
        key, _, value = a.partition("=")
        if key == "--payload":
            payload = value.split(",")
        elif key == "--lua-desync":
            if payload is None:
                fail(f"{name}: a step before --payload: {a}")
            if wanted in payload:
                out.append(check_step(name, value, blobs))
        elif key not in (
            *("--name", "--filter-tcp", "--filter-udp", "--filter-l7", "--import"),
            *("--hostlist", "--hostlist-domains"),
        ):
            fail(f"{name}: unknown option {a}")
    if not out:
        fail(f"{name}: no steps for {wanted}")
    return out


def strategy(name, blob_files):
    """winws2's arguments for one strategy, and the blob files it reads."""
    blobs, inline = set(), {}
    if name in TURKEY:
        discovery = stun = [f"--lua-desync=fake:blob={VOICE_FAKE}:repeats=6"]
        blobs.add(VOICE_FAKE)
        main = media = [check_step(name, s, blobs) for s in TURKEY[name]]
    else:
        file = "general.bat" if name == "GENERAL" else f"general ({name}).bat"
        common, prof = profiles(upstream(file).decode().replace("\r", ""))
        for a in common:
            if a.startswith("--blob="):
                k, _, v = a[len("--blob=") :].partition(":")
                if not re.fullmatch(r"0x[0-9A-Fa-f]+", v):
                    fail(f"{name}: odd blob {a}")
                inline[k] = v
        for need in ("Discord Voice", "Discord Media", "Domain TLS"):
            if need not in prof:
                fail(f"{name}: no profile {need}")
        discovery = desync(name, prof["Discord Voice"], "discord_ip_discovery", blobs)
        stun = desync(name, prof["Discord Voice"], "stun", blobs)
        media = desync(name, prof["Discord Media"], "tls_client_hello", blobs)
        main = desync(name, prof["Domain TLS"], "tls_client_hello", blobs)

    args, used = [], []
    for b in sorted(blobs - BUILT_IN_BLOBS):
        if b in inline:
            args.append(f"--blob={b}:{inline[b]}")
        elif b in blob_files:
            args.append(f"--blob={b}:@{blob_files[b]}")
            used.append(blob_files[b])
        else:
            fail(f"{name}: unknown blob {b}")
    voice_ports = ",".join(f"{a}-{b}" for a, b in VOICE_PORTS)
    media_ports = ",".join(str(p) for p in TLS_PORTS if p != 443)
    ours = "--filter-applist=discord"
    # The discovery packet is Discord's alone, whichever socket it leaves from. STUN is not.
    args += ["--name=voice", f"--filter-udp={voice_ports}", "--filter-l7=discord"]
    args += ["--payload=discord_ip_discovery", *discovery]
    args += ["--new", "--name=stun", f"--filter-udp={voice_ports}", "--filter-l7=stun", ours]
    args += ["--payload=stun", *stun]
    args += ["--new", "--name=media", f"--filter-tcp={media_ports}", ours]
    args += ["--hostlist-domains=discord.media", "--payload=tls_client_hello", *media]
    args += ["--new", "--name=main", "--filter-tcp=443", ours, "--hostlist=hosts.txt"]
    args += ["--payload=tls_client_hello", *main]
    return args, used


# --- the driver's filter ---------------------------------------------------------------------------


def ranges():
    nets = [ipaddress.ip_network(n) for text in NETS.values() for n in text.split()]
    for v, field in ((4, "ip"), (6, "ipv6")):
        merged = []
        for lo, hi in sorted((n[0], n[-1]) for n in nets if n.version == v):
            if merged and int(lo) <= int(merged[-1][1]) + 1:
                merged[-1][1] = max(hi, merged[-1][1])
            else:
                merged.append([lo, hi])
        for lo, hi in merged:
            yield field, lo, hi


def filter_text():
    def nets(field):
        return "\n    or ".join(f"({f}.{field} >= {a} and {f}.{field} <= {b})" for f, a, b in ranges())

    def ports(field):
        return " or ".join(f"tcp.{field} == {p}" for p in TLS_PORTS)

    voice = " or ".join(f"(udp.DstPort >= {a} and udp.DstPort <= {b})" for a, b in VOICE_PORTS)
    text = f"""!impostor and !loopback and (
  outbound and (
    {nets("DstAddr")}
  ) and (
    ({ports("DstPort")}) and (tcp.PayloadLength > 0 or tcp.Syn or tcp.Fin or tcp.Rst)
    or ({voice}) and udp.PayloadLength >= 20 and udp.Payload[0] < 0x40 and udp.Payload32[1] == 0x2112A442
  )
  or outbound and ({voice}) and udp.PayloadLength == 74 and udp.Payload32[0] == 0x00010046
    and udp.Payload32[2] == 0 and udp.Payload32[3] == 0 and udp.Payload32[17] == 0
  or inbound and (tcp.Syn or tcp.Fin or tcp.Rst) and ({ports("SrcPort")}) and (
    {nets("SrcAddr")}
  )
)
"""
    # WinDivert compiles at most 256 tests; winws2 reads at most 16 KB.
    tests = len(re.findall(r"[<>=]=|[<>](?!=)", text)) + 12
    if tests > 250 or len(text) > 16000:
        fail(f"the filter is too long for WinDivert: {tests} tests, {len(text)} characters")
    return text


# --- the files -------------------------------------------------------------------------------------


def windivert():
    data = get(WINDIVERT)
    if sha(data) != WINDIVERT_SHA256:
        fail(f"{WINDIVERT} has another hash: {sha(data)}")
    return zipfile.ZipFile(io.BytesIO(data))


def generate():
    listing = upstream("lists/list-general.txt").decode().lower().split()
    hosts = sorted({h for h in listing if "discord" in h or h == "dis.gd"})
    for must in ("discord.com", "discord.gg", "discord.media", "discordapp.com", "discordapp.net"):
        if must not in hosts:
            fail(f"{must} is not in Flowseal's list any more")
    blobs_lua = upstream("lua/blobs.lua").decode()
    blob_files = dict(re.findall(r'^\s*(\w+)\s*=\s*"([\w.]+\.bin)"', blobs_lua, re.M))

    strategies, used = [], set()
    for name in ORDER:
        args, files = strategy(name, blob_files)
        same = next((s["name"] for s in strategies if s["args"] == args), None)
        if same:
            fail(f"{name} is the same as {same} for Discord: take it out of ORDER")
        strategies.append({"name": name, "args": args})
        used |= set(files)

    made = {
        "filter.txt": filter_text().encode(),
        "hosts.txt": ("\n".join(hosts) + "\n").encode(),
    }
    files = []
    for path in (
        *("bin/winws2.exe", "bin/cygwin1.dll", "lua/zapret-lib.lua", "lua/zapret-antidpi.lua"),
        *(f"bin/{b}" for b in sorted(used)),
    ):
        files.append({"name": path.split("/")[1], "sha256": sha(upstream(path)), "url": RAW + path})
    archive = windivert()
    for name in ("WinDivert.dll", "WinDivert64.sys"):
        member = f"WinDivert-2.2.2-A/x64/{name}"
        digest = sha(archive.read(member))
        files.append({"name": name, "sha256": digest, "url": WINDIVERT, "member": member})
    files += [{"name": n, "sha256": sha(d)} for n, d in made.items()]
    data = {
        "revision": REVISION,
        "flowseal": COMMIT,
        "common": [
            *("--wf-raw=@filter.txt", "--lua-init=@zapret-lib.lua", "--lua-init=@zapret-antidpi.lua"),
            f"--applist=discord:{PROGRAMS}",
        ],
        "strategies": strategies,
        "files": files,
    }
    return {"flow.json": (json.dumps(data, indent=1) + "\n").encode(), **made}


def fetch(out):
    out.mkdir(parents=True, exist_ok=True)
    archive = None
    for f in json.loads((OUT / "flow.json").read_text(encoding="utf-8"))["files"]:
        if "url" not in f:
            data = (OUT / f["name"]).read_bytes()
        elif "member" in f:
            archive = archive or windivert()
            data = archive.read(f["member"])
        else:
            data = get(f["url"])
        if sha(data) != f["sha256"]:
            fail(f"{f['name']} is not the pinned file: {sha(data)}")
        (out / f["name"]).write_bytes(data)
        print(f"{f['sha256']}  {f['name']}")


def main():
    args = sys.argv[1:]
    if args[:1] == ["--fetch"] and len(args) == 2:
        return fetch(Path(args[1]))
    if args not in ([], ["--check"]):
        sys.exit(__doc__)
    stale = []
    for name, data in generate().items():
        path = OUT / name
        if not args:
            path.write_bytes(data)
            print(f"wrote {path.relative_to(ROOT)}")
        elif not path.exists() or path.read_bytes() != data:
            stale.append(name)
    if stale:
        fail(f"not up to date: {', '.join(stale)}")


main()

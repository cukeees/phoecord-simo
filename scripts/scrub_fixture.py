#!/usr/bin/env python3
"""Rewrite a decoded Discord Gateway event into a fixture that carries no real data (task 2.1.10).

"Rewritten, not redacted" (docs/research/phoenix-recon.md, "Fixtures"): every key, the nesting,
and each value's JSON type are kept exactly; every string and every snowflake-shaped value
(string or integer, keys included) is replaced with an invented one. Nothing is deleted from the
shape, so a fixture still has the same fields a real event would, just with no real content.

Snowflakes get a *consistent* invented replacement: the same real id maps to the same fake id
everywhere it appears in one run (a message's author id and the same id inside a mention stay
recognizably "the same person"), and across files too with `--map`. Every other string is just
replaced once, in place, built from its own key so the fixture still reads as "a username", "a
URL", "an email" without being one; two different real values may end up with the same fake one,
and that is fine; nothing here needs to be reversible except through `--map`.

Besides strings and snowflakes, millisecond timestamps, the dates in seconds under keys such as
`expires_at`, name and role colours, counts that single out a server and facts about the account
become fixed values, and of the linked services one stays. The few strings a test reads as an
enum (presence statuses, `data_mode`) survive when, and only when, they are one of its known values.

Usage:
    python -I scripts/scrub_fixture.py RECORDED_DIR -o OUTPUT_DIR --dir
    python -I scripts/scrub_fixture.py INPUT.json -o OUTPUT.json [--map snowflakes.json]
    python -I scripts/scrub_fixture.py --self-test

INPUT is one decoded Gateway event as JSON (an object, commonly with "op"/"t"/"s"/"d"), or a JSON
array of several. --map reads and updates a local id-mapping file (real snowflake -> fake
snowflake): pass the same file across every fixture from one capture so repeated ids stay
consistent, and never commit that file — it is the key that would undo the scrub.

With --dir, INPUT is the folder `phoecord dev record-fixtures` filled: every *.json in it is
scrubbed with one map that stays in memory (with --trim N, long lists and maps keyed by ids are
first cut to N entries, so less of a real account is kept at all), the result is checked for real ids and names that got
through (then nothing is written), and what was kept as captured is listed for the human review.
"""

import argparse
import json
import re
import shutil
import sys
import tempfile
from pathlib import Path

SNOWFLAKE_RE = re.compile(r"^\d{15,20}$")
EMBEDDED_ID_RE = re.compile(r"(?<!\d)\d{15,20}(?!\d)")
# A snowflake's millisecond timestamp alone is in this range for 2015-2040; a bare integer outside
# it (counts, permission bitfields that fit a JS-safe int, flags) is not treated as an id.
SNOWFLAKE_INT_MIN = 4 * 10**16

ISO_RE = re.compile(
    r"^(\d{4}-\d{2}-\d{2})T(\d{2}:\d{2}:\d{2})(\.\d+)?(Z|[+-]\d{2}:?\d{2})?$"
)

FIXED_MS = 1577836800000  # 2020-01-01T00:00:00Z
FIXED_S = FIXED_MS // 1000
FIXED_COLOR = 0x5865F2
# Plausible "now" ranges (2014-2039) in milliseconds and in seconds.
MS_RANGE = range(1_400_000_000_000, 2_200_000_000_000)
S_RANGE = range(1_400_000_000, 2_200_000_000)
SECOND_KEYS = ("expires_at", "created_at", "start", "end", "since", "premium_since")
COLOR_KEYS = (
    "color",
    "colors",
    "primary_color",
    "secondary_color",
    "tertiary_color",
    "accent_color",
    "theme_colors",
    "banner_color",
)

# Counts that single out a server or an account, and facts about the account (age check, second
# factors, subscription, badges): any value other than nothing becomes 1.
FIXED_ONE_KEYS = (
    "member_count",
    "approximate_member_count",
    "approximate_presence_count",
    "premium_subscription_count",
    "message_count",
    "total_message_sent",
    "last_viewed",
    "age_verification_status",
    "age_gated_features",
    "authenticator_types",
    "premium_type",
    "premium_usage_flags",
    "purchased_flags",
    "public_flags",
    "active_perks_bitmask",
)
# Yes-or-no facts about the account.
FIXED_FALSE_KEYS = ("mfa_enabled", "nsfw_allowed")
# Which services an account has linked is personal: one entry stays, of this type.
LINKED_SERVICE = "github"

# Fields whose value is one of a short fixed list: kept when it is on the list, since tests and
# plugins read it. Anything else under the same key is rewritten like every other string.
STATUSES = ("online", "idle", "dnd", "offline", "invisible")
ENUMS = {
    "status": STATUSES,
    "desktop": STATUSES,
    "mobile": STATUSES,
    "web": STATUSES,
    "embedded": STATUSES,
    "vr": STATUSES,
    "data_mode": ("full", "partial"),
}

# Keys whose real value must not show up anywhere in a scrubbed recording.
IDENTITY_KEYS = (
    "username",
    "global_name",
    "legacy_username",
    "nick",
    "display_name",
    "name",
    "email",
    "phone",
    "content",
    "bio",
    "session_id",
    "resume_gateway_url",
    "analytics_token",
)
# Shorter real values are too likely to be part of an ordinary key or word.
IDENTITY_MIN = 4

NAME_POOL = ["Alex", "Sam", "Jordan", "Taylor", "Riley", "Morgan", "Casey", "Drew"]

# Structural/enum fields, never personal data by themselves: the Gateway envelope ("op", "t",
# "s") and Discord's own short, fixed-vocabulary "type" discriminators (channel type, embed type,
# activity type, ...). A fixture needs "t" intact to be loadable by event name at all.
PASSTHROUGH_KEYS = ("op", "t", "s", "type")

EMAIL_KEYS = ("email",)
PHONE_KEYS = ("phone",)
SECRET_KEYS = (
    "token",
    "secret",
    "resume_gateway_url",
    "analytics_token",
    "session_id",
    "cookie",
    "password",
    "backup_codes",
)
URL_KEYS_SUFFIX = ("_url", "url")
HASH_KEYS_SUFFIX = ("_hash", "avatar", "banner", "splash", "discovery_splash", "icon")
NAME_KEYS = ("username", "global_name", "nick", "display_name", "tag")
TEXT_KEYS = ("content", "description", "topic", "bio", "about_me", "custom_status", "reason")


class Scrubber:
    """One run (or, with a loaded `--map`, one coordinated set of files) worth of state: the
    snowflake map and a counter so every other placeholder is unique."""

    def __init__(self, id_map=None):
        self.id_map = dict(id_map or {})
        self.counter = 0
        # (key, value) of every string let through as captured, for the report.
        self.kept = set()

    def keep(self, key, value):
        if isinstance(value, str):
            self.kept.add((key, value))

    def next_n(self):
        self.counter += 1
        return self.counter

    def fake_snowflake(self, real):
        if real not in self.id_map:
            # Keep the same digit count: a 17-digit real id gets a 17-digit fake one, so a fixture
            # keeps looking like a snowflake to code that validates the shape.
            digits = len(real)
            fake_n = len(self.id_map) + 1
            fake = str(10 ** (digits - 1) + fake_n).rjust(digits, "0")
            self.id_map[real] = fake[:digits]
        return self.id_map[real]

    def fake_string(self, key, value):
        key = (key or "").lower()
        n = self.next_n()
        if any(k in key for k in EMAIL_KEYS):
            return f"user{n}@example.invalid"
        if any(k in key for k in PHONE_KEYS):
            return f"+1-555-{n:04d}"
        if key in SECRET_KEYS or any(key.endswith(s) for s in ("_token", "_secret")):
            return f"scrubbed-{key}-{n}"
        if key in HASH_KEYS_SUFFIX or any(key.endswith(s) for s in ("_hash",)):
            return f"{n:032x}"
        if key in URL_KEYS_SUFFIX or any(key.endswith(s) for s in URL_KEYS_SUFFIX):
            return f"https://example.invalid/{key}/{n}"
        if key in NAME_KEYS:
            return f"{NAME_POOL[n % len(NAME_POOL)]}{n}"
        if key in TEXT_KEYS:
            return f"lorem ipsum fixture text {n}"
        m = ISO_RE.match(value)
        if m:
            date, time, frac, tz = m.groups()
            zeros = "." + "0" * (len(frac) - 1) if frac else ""
            return f"2020-01-01T00:00:{n % 60:02d}{zeros}{tz or 'Z'}"
        return f"redacted-{key or 'value'}-{n}"

    def scrub_string(self, key, value):
        if SNOWFLAKE_RE.match(value):
            return self.fake_snowflake(value)
        return self.fake_string(key, value)

    def scrub_key(self, key):
        return EMBEDDED_ID_RE.sub(lambda m: self.fake_snowflake(m.group()), key)

    def scrub_value(self, key, value):
        if key in PASSTHROUGH_KEYS and not isinstance(value, (dict, list)):
            self.keep(key, value)
            return value
        if isinstance(value, str):
            if value in ENUMS.get(key, ()):
                self.keep(key, value)
                return value
            return self.scrub_string(key, value)
        if isinstance(value, bool):
            # bool is an int subclass in Python; keep it before the int check below.
            return value and key not in FIXED_FALSE_KEYS
        if isinstance(value, int) and value >= SNOWFLAKE_INT_MIN:
            return int(self.fake_snowflake(str(value)))
        if isinstance(value, int):
            if key in FIXED_ONE_KEYS:
                return min(value, 1)
            if value in MS_RANGE:
                return FIXED_MS
            if key in SECOND_KEYS and value in S_RANGE:
                return FIXED_S
            if key in COLOR_KEYS and value > 0:
                return FIXED_COLOR
        if isinstance(value, dict):
            return {self.scrub_key(k): self.scrub_value(k, v) for k, v in value.items()}
        if isinstance(value, list):
            if key == "connected_accounts" and value:
                first = self.scrub_value(key, value[0])
                if isinstance(first, dict) and "type" in first:
                    first["type"] = LINKED_SERVICE
                return [first]
            out = [self.scrub_value(key, v) for v in value]
            return out[:1] if key == "authenticator_types" else out
        return value

    def scrub(self, event):
        return self.scrub_value(None, event)


def run(input_path, output_path, map_path):
    data = json.loads(Path(input_path).read_text(encoding="utf-8"))
    id_map = {}
    if map_path and Path(map_path).exists():
        id_map = json.loads(Path(map_path).read_text(encoding="utf-8"))
    scrubber = Scrubber(id_map)
    scrubbed = scrubber.scrub(data)
    Path(output_path).write_text(
        json.dumps(scrubbed, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
    )
    if map_path:
        Path(map_path).write_text(
            json.dumps(scrubber.id_map, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )


class LeakError(Exception):
    """A real value got through. The message names the file and the field, never the value."""


def walk(value, key=None):
    """Yield (key, leaf) for every leaf, and (None, name) for every object key."""
    if isinstance(value, dict):
        for k, v in value.items():
            yield None, k
            yield from walk(v, k)
    elif isinstance(value, list):
        for v in value:
            yield from walk(v, key)
    else:
        yield key, value


def find_leaks(name, scrubbed, identities, real_ids):
    leaks = []
    if real_ids.intersection(EMBEDDED_ID_RE.findall(json.dumps(scrubbed))):
        leaks.append(f"{name}: a real id")
    for key, leaf in walk(scrubbed):
        if isinstance(leaf, str) and leaf in identities:
            where = "an object key" if key is None else f"the value of {key!r}"
            leaks.append(f"{name}: a real {identities[leaf]!r} as {where}")
    return leaks


def trim(value, keep):
    """Cut a recording down to a sample before it is scrubbed: a list keeps `keep` items of each
    `type`, an object keyed by ids keeps `keep` entries, an object with named fields keeps all."""
    if isinstance(value, list):
        seen, out = {}, []
        for item in value:
            kind = item.get("type") if isinstance(item, dict) else None
            if isinstance(kind, (dict, list)):
                kind = None
            seen[kind] = seen.get(kind, 0) + 1
            if seen[kind] <= keep:
                out.append(trim(item, keep))
        return out
    if isinstance(value, dict):
        items = list(value.items())
        if items and all(EMBEDDED_ID_RE.search(k) for k, _ in items):
            items = items[:keep]
        return {k: trim(v, keep) for k, v in items}
    return value


def run_dir(input_dir, output_dir, keep=None):
    """Scrub a whole recording; returns the report for the human review."""
    inputs = sorted(Path(input_dir).glob("*.json"))
    if not inputs:
        raise FileNotFoundError(f"no *.json in {input_dir}")
    events = {p.name: json.loads(p.read_text(encoding="utf-8")) for p in inputs}
    identities = {}
    for event in events.values():
        for key, leaf in walk(event):
            if key not in IDENTITY_KEYS or not isinstance(leaf, str):
                continue
            # A real value that spells a field name ("name") cannot be told from the field.
            if len(leaf) >= IDENTITY_MIN and leaf not in IDENTITY_KEYS:
                identities[leaf] = key
    scrubber = Scrubber()
    scrubbed, report = {}, []
    for name, event in events.items():
        scrubber.kept = set()
        scrubbed[name] = scrubber.scrub(event if keep is None else trim(event, keep))
        kept = ", ".join(f"{k}={v}" for k, v in sorted(scrubber.kept))
        report.append(f"{name}: strings kept as captured: {kept}")
    real_ids = set(scrubber.id_map)
    leaks = set()
    for name, event in scrubbed.items():
        leaks.update(find_leaks(name, event, identities, real_ids))
    if leaks:
        raise LeakError("\n".join(sorted(leaks)))
    Path(output_dir).mkdir(parents=True, exist_ok=True)
    for name, event in scrubbed.items():
        text = json.dumps(event, indent=2, ensure_ascii=False) + "\n"
        (Path(output_dir) / name).write_text(text, encoding="utf-8", newline="\n")
    return "\n".join(report)


def self_test():
    s = Scrubber()
    event = {
        "op": 0,
        "t": "MESSAGE_CREATE",
        "s": 42,
        "d": {
            "id": "1234567890123456789",
            "channel_id": "1234567890123456789",
            "content": "hey, my number is 555-1234",
            "author": {
                "id": "9876543210987654321",
                "username": "realname123",
                "email": "realname123@gmail.com",
                "avatar": "abcdef0123456789abcdef0123456789",
            },
            "mentions": [{"id": "1234567890123456789", "username": "realname123"}],
            "timestamp": "2026-11-25T10:00:00.123000+00:00",
            "flags": 0,
            "pinned": False,
        },
    }
    out = s.scrub(event)
    assert out["op"] == 0 and out["s"] == 42, "non-identifying numbers are untouched"
    assert out["t"] == "MESSAGE_CREATE", "the envelope's event name is not personal data"
    assert out["d"]["pinned"] is False, "booleans survive"
    assert out["d"]["id"] == out["d"]["mentions"][0]["id"], "repeated snowflake stays consistent"
    assert out["d"]["id"] == out["d"]["channel_id"], "two different real ids of equal digit count can collide, which is fine"
    assert out["d"]["id"] != "1234567890123456789", "the real id is gone"
    assert len(out["d"]["id"]) == 19, "digit count (shape) is preserved"
    assert "@" in out["d"]["author"]["email"] and "gmail" not in out["d"]["author"]["email"]
    assert out["d"]["content"] != event["d"]["content"] and "555-1234" not in out["d"]["content"]
    assert out["d"]["author"]["username"] != "realname123"
    assert re.match(r"^[0-9a-f]{32}$", out["d"]["author"]["avatar"])
    assert out["d"]["timestamp"].startswith("2020-01-01T00:00:") and out["d"]["timestamp"].endswith("+00:00")
    assert set(out.keys()) == set(event.keys()), "no field is dropped or added"
    assert set(out["d"].keys()) == set(event["d"].keys())

    # --map round trip: the same real id scrubbed in two separate runs with a shared map stays
    # the same fake id, the way two fixtures from one capture need to.
    shared = {}
    a = Scrubber(shared).scrub({"id": "1111111111111111111"})
    shared = Scrubber(shared).id_map
    b = Scrubber(shared).scrub({"id": "1111111111111111111"})
    assert a["id"] == b["id"], "a shared map keeps the same real id consistent across runs"

    self_test_values()
    self_test_facts()
    self_test_dir()
    self_test_trim()
    print("scrub_fixture self-test: all assertions passed")


def self_test_values():
    """Values a test reads as an enum survive; numbers that date or describe a person do not."""
    out = Scrubber().scrub(
        {
            "d": {
                "data_mode": "partial",
                "status": "idle",
                "client_status": {"desktop": "online", "mobile": "dnd"},
                "custom": {"status": "feeling like a real person"},
                "web": "https://real.example.org",
                "last_modified": 1796120000123,
                "activities": [{"created_at": 1796120000123, "timestamps": {"start": 1796120000}}],
                "avatar_decoration_data": {"expires_at": 1796120000},
                "colors": {"primary_color": 1193046, "secondary_color": None},
                "color": 0,
                "experiments": [[2934888880, 1, 0, 1]],
                "keyed": {"user:1234567890123456789": 1},
            }
        }
    )["d"]
    assert out["data_mode"] == "partial" and out["status"] == "idle"
    assert out["client_status"] == {"desktop": "online", "mobile": "dnd"}
    assert out["custom"]["status"].startswith("redacted-"), "only the fixed vocabulary survives"
    assert "real.example" not in out["web"]
    assert out["last_modified"] == FIXED_MS
    assert out["activities"][0] == {"created_at": FIXED_MS, "timestamps": {"start": FIXED_S}}
    assert out["avatar_decoration_data"]["expires_at"] == FIXED_S
    assert out["colors"] == {"primary_color": FIXED_COLOR, "secondary_color": None}
    assert out["color"] == 0, "no colour stays no colour"
    assert out["experiments"] == [[2934888880, 1, 0, 1]], "rollout hashes are not dates"
    assert "1234567890123456789" not in json.dumps(out), "an id inside a longer key goes too"


def self_test_facts():
    """Numbers and lists that describe the account or single out a server."""
    out = Scrubber().scrub(
        {
            "member_count": 306310,
            "total_message_sent": 6321,
            "premium_subscription_count": 0,
            "last_viewed": 4334,
            "age_verification_status": 3,
            "age_gated_features": 687,
            "premium_type": 2,
            "public_flags": 128,
            "authenticator_types": [1, 2],
            "connected_accounts": [
                {"type": "steam", "name": "someone", "verified": True},
                {"type": "xbox", "name": "someone", "verified": True},
            ],
            "position": 7,
        }
    )
    assert (out["member_count"], out["total_message_sent"], out["last_viewed"]) == (1, 1, 1)
    assert out["premium_subscription_count"] == 0, "nothing stays nothing"
    assert (out["age_verification_status"], out["age_gated_features"]) == (1, 1)
    assert (out["premium_type"], out["public_flags"]) == (1, 1)
    assert out["authenticator_types"] == [1], "which second factors the account has is not kept"
    assert len(out["connected_accounts"]) == 1, "which services are linked is not kept"
    assert out["connected_accounts"][0]["type"] == "github"
    assert set(out["connected_accounts"][0]) == {"type", "name", "verified"}
    assert out["position"] == 7, "ordinary numbers stay"
    out = Scrubber().scrub(
        {"joined_at": "2024-03-05T07:08:09.137658+00:00", "mfa_enabled": True, "nsfw_allowed": True, "muted": True}
    )
    assert out["joined_at"].endswith(".000000+00:00"), "microseconds would match a real member"
    assert out["mfa_enabled"] is False and out["nsfw_allowed"] is False and out["muted"] is True


def self_test_trim():
    """A big recording is cut to a sample: every key stays, long lists and id maps get short."""
    with tempfile.TemporaryDirectory() as tmp:
        src = Path(tmp) / "in"
        src.mkdir()
        # A channel someone really called "name" is no leak of the field "name".
        (src / "GUILD_CREATE.json").write_text(json.dumps({"d": {"name": "name"}}), encoding="utf-8")
        run_dir(src, Path(tmp) / "out")
    event = {
        "d": {
            "guilds": [{"id": str(i), "channels": [{"type": j % 2, "n": j} for j in range(9)]} for i in range(9)],
            "ids": [1, 2, 3, 4, 5],
            "by_id": {str(1170000000000000000 + i): {"x": i} for i in range(5)},
            "fields": {"a": 1, "b": 2, "c": 3},
        }
    }
    d = trim(event, 2)["d"]
    assert len(d["guilds"]) == 2 and d["ids"] == [1, 2]
    assert [c["type"] for c in d["guilds"][0]["channels"]] == [0, 1, 0, 1], "two of each type"
    assert len(d["by_id"]) == 2, "a map keyed by ids is a list in disguise"
    assert d["fields"] == event["d"]["fields"], "an object with named fields keeps them all"
    assert len(event["d"]["guilds"]) == 9, "the input is left alone"
    with tempfile.TemporaryDirectory() as tmp:
        src, dst = Path(tmp) / "in", Path(tmp) / "out"
        src.mkdir()
        (src / "READY.json").write_text(json.dumps(event), encoding="utf-8")
        run_dir(src, dst, keep=2)
        out = json.loads((dst / "READY.json").read_text(encoding="utf-8"))
        assert len(out["d"]["guilds"]) == 2


def self_test_dir():
    """A whole recording at once: one map in memory, and a check that nothing real got through."""
    with tempfile.TemporaryDirectory() as tmp:
        src, dst = Path(tmp) / "in", Path(tmp) / "out"
        src.mkdir()
        (src / "CONNECTION.txt").write_text("Etf Zstd\n", encoding="utf-8")
        author = {"id": 1170000000000000007, "username": "realperson"}
        (src / "MESSAGE_CREATE.json").write_text(
            json.dumps({"op": 0, "t": "MESSAGE_CREATE", "d": {"author": author, "content": "real words"}}),
            encoding="utf-8",
        )
        (src / "TYPING_START.json").write_text(
            json.dumps({"op": 0, "t": "TYPING_START", "d": {"user_id": str(author["id"])}}),
            encoding="utf-8",
        )
        report = run_dir(src, dst)
        assert sorted(p.name for p in dst.iterdir()) == ["MESSAGE_CREATE.json", "TYPING_START.json"]
        assert sorted(p.name for p in src.iterdir()) == [
            "CONNECTION.txt", "MESSAGE_CREATE.json", "TYPING_START.json"
        ], "no map file is written"
        message = json.loads((dst / "MESSAGE_CREATE.json").read_text(encoding="utf-8"))
        typing = json.loads((dst / "TYPING_START.json").read_text(encoding="utf-8"))
        assert str(message["d"]["author"]["id"]) == typing["d"]["user_id"], "one map for all files"
        assert "MESSAGE_CREATE" in report, "the report lists what was kept as captured"
        assert "realperson" not in report and str(author["id"]) not in report

        # A real name used as a map key is not something the scrubber rewrites: it must stop.
        (src / "READY.json").write_text(
            json.dumps({"op": 0, "t": "READY", "d": {"notes": {"realperson": 1}}}), encoding="utf-8"
        )
        shutil.rmtree(dst)
        try:
            run_dir(src, dst)
        except LeakError as e:
            assert "READY.json" in str(e) and "realperson" not in str(e)
        else:
            raise AssertionError("a leaked name was not caught")
        assert not dst.exists(), "nothing is written when something leaked"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("input", nargs="?", help="decoded Gateway event, as JSON")
    parser.add_argument("-o", "--output", help="where to write the scrubbed fixture")
    parser.add_argument("--map", help="id-mapping file to read and update (never commit it)")
    parser.add_argument("--dir", action="store_true", help="INPUT and OUTPUT are folders (a recording)")
    parser.add_argument("--trim", type=int, metavar="N", help="with --dir: keep N list items of each type")
    parser.add_argument("--self-test", action="store_true", help="run the built-in assertions and exit")
    args = parser.parse_args()

    if args.self_test:
        self_test()
        return
    if not args.input or not args.output:
        parser.error("INPUT and -o/--output are required unless --self-test is given")
    if args.dir:
        if args.map:
            parser.error("--dir keeps its map in memory; --map does not apply")
        try:
            print(run_dir(args.input, args.output, keep=args.trim))
        except LeakError as e:
            sys.exit(f"nothing written, real values got through:\n{e}")
        return
    run(args.input, args.output, args.map)
    print(f"wrote {args.output}")


if __name__ == "__main__":
    main()

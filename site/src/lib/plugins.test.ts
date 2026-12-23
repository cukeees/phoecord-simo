import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { parsePluginsMd, loadPlugins, releaseOf, slugOf, absoluteLinks } from "./plugins.ts";
import { parseSettingsRs, parseFtl, settingsOf, labelOf, idKey } from "./settings.ts";

const md = `# Plugins

## Vencord plugins

| Plugin | What it does | Layer | v1.0 | Where |
|:---|:---|:---|:---|:---|
| ClearURLs | Strip tracking parameters | 🌐 Network | v1.0 | done |
| ConsoleJanitor | Silence console noise | ⛔ N/A | — | web console only |
| FakeDeafen | Look deafened | 🌐 Network | v1.0 | done: data — \`/phoecord fakedeafen [on\\|off]\` |
| BetterGifPicker | Server folders | 🎨 UI | v1.0 | 2 |
| Detector | Flag members | 🌐 + 🎨 | — | partial: data |

## Vencord core modules

| Module | What it does | Layer | v1.0 | PhoeCord |
|:---|:---|:---|:---|:---|
| Settings | Vencord settings UI | ♻️ Replaced | — | settings tab |

## Owner's userplugins

| Plugin | What it does | Layer | v1.0 | Where |
|:---|:---|:---|:---|:---|
| rmcord | Bulk-delete | 🌐 + 🎨 | v1.0 | done: data |

## Other desktop plugins (2.4.23)

| Plugin | What it does | Layer | v1.0 | Where |
|:---|:---|:---|:---|:---|
| WebRichPresence (arRPC) | Rich Presence from apps | 🖌️ Theme | — | ✅ 2.4.14 (\`web_rpc\`): shown |

## How to read "Where"

| Plugin | What it does | Layer | v1.0 | Where |
|:---|:---|:---|:---|:---|
| NotAPlugin | x | 🎨 UI | 1.x | 2 |
`;

test("parses rows of every section", () => {
  const p = parsePluginsMd(md);
  assert.equal(p.length, 8);
  assert.deepEqual(p.map((x) => x.section), ["vencord", "vencord", "vencord", "vencord", "vencord", "core", "userplugin", "desktop"]);
});

test("maps status", () => {
  const by = Object.fromEntries(parsePluginsMd(md).map((x) => [x.name, x]));
  assert.equal(by.ClearURLs.status, "done");
  assert.equal(by.ConsoleJanitor.status, "na");
  assert.equal(by.BetterGifPicker.status, "planned");
  assert.equal(by.Detector.status, "partial");
  assert.equal(by.Settings.status, "replaced");
  assert.equal(by.ClearURLs.layer, "network");
  assert.equal(by.Detector.layer, "network+ui");
});

test("escaped pipes stay inside a cell", () => {
  const fd = parsePluginsMd(md).find((x) => x.name === "FakeDeafen")!;
  assert.equal(fd.status, "done");
  assert.equal(fd.target, "v1.0");
});

test("keeps the note, the release and a slug", () => {
  const by = Object.fromEntries(parsePluginsMd(md).map((x) => [x.name, x]));
  assert.equal(by.FakeDeafen.note, "done: data — `/phoecord fakedeafen [on|off]`");
  assert.equal(by.Settings.note, "settings tab");
  assert.equal(releaseOf(by.ClearURLs.target), "v1.0");
  assert.equal(releaseOf(by.BetterGifPicker.target), "v1.0");
  assert.equal(releaseOf(by.Detector.target), "none");
  assert.equal(by.ClearURLs.slug, "ClearURLs");
  assert.equal(slugOf("WebRichPresence (arRPC)"), "WebRichPresence-arRPC");
});

test("a note's relative links point into docs/ on GitHub", () => {
  const base = "https://github.com/o/r/blob/main/docs";
  assert.equal(
    absoluteLinks("see [plan](phase-1/ai/plan.md), [recon](https://x.y/8) and [top](#a)", base),
    `see [plan](${base}/phase-1/ai/plan.md), [recon](https://x.y/8) and [top](#a)`,
  );
});

test("reads the desktop section and a ✅ row as done", () => {
  const w = parsePluginsMd(md).find((x) => x.section === "desktop")!;
  assert.equal(w.name, "WebRichPresence (arRPC)");
  assert.equal(w.layer, "theme");
  assert.equal(w.status, "done");
  assert.equal(w.slug, "WebRichPresence-arRPC");
});

const rs = `
pub const KNOWN: &[&str] = &["clear_urls"];

pub fn specs(id: &str) -> Vec<SettingSpec> {
    match id {
        "anonymise_file_names" => vec![
            SettingSpec::new(
                "anonymise_by_default",
                SettingKind::Bool,
                Val::Bool(true),
                "setting-anonymise-by-default",
            ),
            SettingSpec::choice(
                "method",
                vec![Val::Int(0), Val::Int(1), Val::Int(2)],
                Val::Int(0),
                "setting-method",
            ),
            SettingSpec::new("consistent", SettingKind::Text, Val::Str("image".into()), "setting-consistent"),
        ],
        "gif_provider_switcher" => vec![SettingSpec::choice(
            "statusToSet",
            vec![Val::Str("online".into()), Val::Str("dnd".into())],
            Val::Str("dnd".into()),
            "setting-status-to-set",
        )],
        "fix_embeds" => vec![
            SettingSpec::choice(
                "twitterDomain",
                crate::fix_embeds::TWITTER_MIRRORS
                    .iter()
                    .map(|m| Val::Str((*m).into()))
                    .collect(),
                Val::Str(crate::fix_embeds::TWITTER_MIRRORS[0].into()),
                "setting-fix-embeds-twitter-domain",
            ),
            SettingSpec::new("customRules", SettingKind::List, Val::List(vec![]), "setting-custom-rules"),
        ],
        _ => Vec::new(),
    }
}
`;

test("parses settings.rs: keys, kinds, defaults and options", () => {
  const m = parseSettingsRs(rs);
  assert.deepEqual([...m.keys()], ["anonymise_file_names", "gif_provider_switcher", "fix_embeds"]);
  assert.deepEqual(m.get("anonymise_file_names"), [
    { key: "anonymise_by_default", kind: "bool", default: "true", options: [], label: "setting-anonymise-by-default" },
    { key: "method", kind: "choice", default: "0", options: ["0", "1", "2"], label: "setting-method" },
    { key: "consistent", kind: "text", default: '"image"', options: [], label: "setting-consistent" },
  ]);
  assert.deepEqual(m.get("gif_provider_switcher")![0].options, ['"online"', '"dnd"']);
  assert.equal(m.get("gif_provider_switcher")![0].default, '"dnd"');
  // Computed options and defaults are left out, never guessed.
  const [domain, rules] = m.get("fix_embeds")!;
  assert.equal(domain.default, null);
  assert.deepEqual(domain.options, []);
  assert.equal(rules.kind, "list");
  assert.equal(rules.default, "[]");
});

test("parses .ftl messages", () => {
  const f = parseFtl("# comment\nsetting-a = One\nsetting-b = Two\n    lines\n\nother = x\n");
  assert.equal(f.get("setting-a"), "One");
  assert.equal(f.get("setting-b"), "Two lines");
  assert.equal(f.get("other"), "x");
});

test("plugin names meet module ids", () => {
  assert.equal(idKey("ClearURLs"), idKey("clear_urls"));
  assert.equal(idKey("GifProviderSwitcher"), idKey("gif_provider_switcher"));
});

test("every plugin module with settings has a row and labels in both languages", () => {
  const names = loadPlugins().map((p) => p.name);
  const ids = names.map((n) => settingsOf(n)?.id).filter(Boolean);
  assert.ok(ids.length >= 50);
  const s = settingsOf("AnonymiseFileNames")!;
  assert.equal(s.id, "anonymise_file_names");
  for (const set of s.settings) {
    assert.notEqual(labelOf(s.id, set.label, "en"), set.label);
    assert.notEqual(labelOf(s.id, set.label, "ru"), labelOf(s.id, set.label, "en"));
  }
});

test("the real docs/PLUGINS.md has plugins in every section", () => {
  const p = loadPlugins();
  assert.ok(p.filter((x) => x.section === "vencord").length > 100);
  assert.ok(p.some((x) => x.section === "userplugin"));
  assert.ok(p.some((x) => x.status === "done"));
  assert.ok(p.some((x) => x.section === "desktop"));
  assert.equal(new Set(p.map((x) => x.slug)).size, p.length, "slugs are unique");
  assert.ok(p.every((x) => x.slug.length > 0));
});

/** The names of the plugins `phoecord_plugins::builtin` registers, archived ones left out. */
function registeredNames(): string[] {
  const src = "../crates/phoecord-plugins/src";
  const lib = readFileSync(`${src}/lib.rs`, "utf8");
  const end = lib.indexOf("let mut plugins: Vec<Box<dyn Plugin>>");
  const start = lib.lastIndexOf("vec![", end);
  assert.ok(start > 0 && end > start, "builtin()'s list was not found in lib.rs");
  // `let petpet = petpet::Petpet::new();` before the list: the variable's module.
  const vars = new Map([...lib.slice(0, start).matchAll(/let (\w+)\s*=\s*(\w+)::/g)].map((m) => [m[1], m[2]]));
  const archived = [...readFileSync("../crates/phoecord-core/src/archived.rs", "utf8").matchAll(/^\s*"([a-z0-9_]+)",$/gm)].map((m) => m[1]);
  const names: string[] = [];
  for (const [, word, path] of lib.slice(start, end).matchAll(/Box::new\(\s*(?:if \w+ \{\s*)?(\w+)(::)?/g)) {
    const mod = path ? word : (vars.get(word) ?? word);
    const file = [`${src}/${mod}.rs`, `${src}/${mod}/mod.rs`].find((f) => existsSync(f));
    assert.ok(file, `no source file for the registered plugin \`${mod}\``);
    const code = readFileSync(file, "utf8");
    // An argument is a string or a `const NAME: &str = "..."` of the same file.
    const text = (arg: string) =>
      arg.startsWith('"') ? arg.slice(1, -1) : new RegExp(`const ${arg}: &(?:'static )?str\\s*=\\s*"([^"]+)"`).exec(code)?.[1];
    const m = /Manifest::new\(\s*("[^"]+"|\w+),\s*("[^"]+"|\w+),/.exec(code);
    const [id, name] = [m && text(m[1]), m && text(m[2])];
    assert.ok(id && name, `no Manifest::new(id, name) read in ${file}`);
    if (!archived.includes(id)) names.push(name);
  }
  return names;
}

test("a plugin registered in the code is never shown as planned", () => {
  const names = registeredNames();
  assert.ok(names.length > 150, `only ${names.length} registered plugins found`);
  const rows = new Map(loadPlugins().map((p) => [p.name.toLowerCase(), p]));
  const wrong = names.flatMap((n) => {
    const row = rows.get(n.toLowerCase());
    if (!row) return [`${n}: no row in docs/PLUGINS.md`];
    return row.status === "done" || row.status === "partial" ? [] : [`${n}: shown as "${row.status}"`];
  });
  assert.deepEqual(wrong, [], 'start the row\'s "Where" cell with "done" or "partial"');
});

test("a row that says it is partial is shown as partial", () => {
  const wrong = loadPlugins()
    .filter((p) => p.status === "done" && /^[^:;.]{0,30}\b(partial|partly|in part)\b/i.test(p.note))
    .map((p) => p.name);
  assert.deepEqual(wrong, []);
});

// Reads the built-in plugins' settings at build time from the same places the setup's settings
// tab does: the specs in crates/phoecord-plugins/src/settings.rs and their labels in the
// plugins' own i18n/<lang>/<id>.ftl. Nothing about a setting is written twice.
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import type { Lang } from "../i18n";

export type SettingKind = "bool" | "number" | "text" | "choice" | "list";

export interface Setting {
  /** The key in the plugin's `config.toml` section. */
  key: string;
  kind: SettingKind;
  /** The default as written in `config.toml`, or null when the code computes it. */
  default: string | null;
  /** A choice's values when they are written out; empty when the code computes them. */
  options: string[];
  /** The label key in the plugin's `.ftl` (`setting-…`). */
  label: string;
}

/** A Rust `Val` literal as `config.toml` would spell it, or null for anything computed. */
function literal(val: string): string | null {
  let m = /^Val::Bool\((true|false)\)$/.exec(val);
  if (m) return m[1];
  m = /^Val::(?:Int|Big|Float)\((-?[0-9_.]+)\)$/.exec(val);
  if (m) return m[1].replace(/_/g, "");
  m = /^Val::Str\("((?:[^"\\]|\\.)*)"\.(?:into|to_string|to_owned)\(\)\)$/.exec(val);
  if (m) return JSON.stringify(m[1].replace(/\\(.)/g, "$1"));
  if (/^Val::Str\(String::new\(\)\)$/.test(val)) return '""';
  if (/^Val::List\((?:vec!\[\]|Vec::new\(\))\)$/.test(val)) return "[]";
  return null;
}

/** Every `Val::…(…)` expression in `src`, with balanced parentheses. */
function vals(src: string): string[] {
  const out: string[] = [];
  const re = /Val::[A-Za-z]+(?=\()/g;
  for (let m; (m = re.exec(src)); ) {
    let depth = 0;
    let i = m.index + m[0].length;
    for (; i < src.length; i++) {
      if (src[i] === "(") depth++;
      else if (src[i] === ")" && --depth === 0) break;
    }
    out.push(src.slice(m.index, i + 1).replace(/\s+/g, ""));
    re.lastIndex = i + 1;
  }
  return out;
}

function spec(call: "new" | "choice", body: string): Setting | null {
  const strings = [...body.matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((m) => m[1]);
  const label = strings.filter((s) => s.startsWith("setting-")).pop();
  if (!strings.length || !label) return null;
  const v = vals(body);
  if (call === "new") {
    const kind = /SettingKind::(\w+)/.exec(body)?.[1].toLowerCase() as SettingKind | undefined;
    if (!kind) return null;
    return { key: strings[0], kind, default: v.length ? literal(v[0]) : null, options: [], label };
  }
  // choice(key, options, default, label): the default is the last value, the options the rest.
  const def = v.length ? literal(v[v.length - 1]) : null;
  const opts = v.slice(0, -1).map(literal);
  return {
    key: strings[0],
    kind: "choice",
    default: def,
    options: opts.length && opts.every((o) => o !== null) ? (opts as string[]) : [],
    label,
  };
}

/** Parses `specs()` of settings.rs: plugin id → its settings, in the settings tab's order. */
export function parseSettingsRs(rs: string): Map<string, Setting[]> {
  const out = new Map<string, Setting[]>();
  const start = rs.indexOf("pub fn specs(");
  if (start < 0) return out;
  const body = rs.slice(start);
  const arms = [...body.matchAll(/^\s*"([a-z0-9_]+)"\s*=>\s*vec!\[/gm)];
  arms.forEach((arm, i) => {
    const end = i + 1 < arms.length ? arms[i + 1].index! : body.length;
    const text = body.slice(arm.index! + arm[0].length, end);
    const calls = [...text.matchAll(/SettingSpec::(new|choice)\(/g)];
    const specs = calls
      .map((c, j) => spec(c[1] as "new" | "choice", text.slice(c.index! + c[0].length, j + 1 < calls.length ? calls[j + 1].index! : text.length)))
      .filter((s): s is Setting => s !== null);
    if (specs.length) out.set(arm[1], specs);
  });
  return out;
}

/** The `key = value` messages of a Fluent file (indented lines continue the value). */
export function parseFtl(ftl: string): Map<string, string> {
  const out = new Map<string, string>();
  let last: string | null = null;
  for (const line of ftl.split(/\r?\n/)) {
    const m = /^([A-Za-z][\w-]*)\s*=\s*(.*)$/.exec(line);
    if (m) {
      last = m[1];
      out.set(last, m[2].trim());
    } else if (last && /^\s+\S/.test(line) && !/^\s*[.[*]/.test(line)) {
      out.set(last, `${out.get(last)} ${line.trim()}`.trim());
    } else {
      last = null;
    }
  }
  return out;
}

/** A plugin name and an id in one form: `ClearURLs` and `clear_urls` both give `clearurls`. */
export function idKey(nameOrId: string): string {
  return nameOrId.toLowerCase().replace(/[^a-z0-9]/g, "");
}

const CRATE = resolve(process.cwd(), "../crates/phoecord-plugins");
let cache: Map<string, Setting[]> | null = null;
const ftlCache = new Map<string, Map<string, string>>();

/** The settings of the plugin called `name` in docs/PLUGINS.md, or an empty list. */
export function settingsOf(name: string): { id: string; settings: Setting[] } | null {
  cache ??= parseSettingsRs(readFileSync(resolve(CRATE, "src/settings.rs"), "utf8"));
  for (const [id, settings] of cache) if (idKey(id) === idKey(name)) return { id, settings };
  return null;
}

/** A setting's label in `lang`, falling back to English and then to the key, as the setup does. */
export function labelOf(id: string, label: string, lang: Lang): string {
  for (const l of [lang, "en"]) {
    const file = resolve(CRATE, "i18n", l, `${id}.ftl`);
    const k = `${l}/${id}`;
    if (!ftlCache.has(k)) ftlCache.set(k, existsSync(file) ? parseFtl(readFileSync(file, "utf8")) : new Map());
    const text = ftlCache.get(k)!.get(label);
    if (text) return text;
  }
  return label;
}

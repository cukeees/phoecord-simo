# Signatures

AOB (array-of-bytes) signatures that let the PhoeCord loader find functions in a specific Discord client build. They live apart from the loader code so they can be updated without rebuilding it (ARCHITECTURE.md, "Finding functions").

**The tables here are public and compiled into PhoeCord** (owner's ruling 2026-11-27, task 2.2.10): `phoenix.toml` holds Desktop Phoenix's, so every user has them without a download and gets new ones with PhoeCord's own signed updates. Add a build's signatures there once `phoecord check` finds them all. Never commit client binaries, disassembly or dumps of them: a signature is a short byte mask plus a name.

## `discord.json`: the last build with a table

`discord.json` names the Phoenix build these tables were checked on, Development 0.1.0.2498. **It is not the list of supported builds**: the Stable and Canary 2.0.x builds PhoeCord supports need no table (see "Builds without a table" below), and Development is no longer supported; the current list is in [`docs/RUNBOOK.md`](../docs/RUNBOOK.md) §3h. It holds that build's version (`desktop`, per OS) and Discord's own package of it (`distros`, per OS and CPU: `version`, `url` on Discord's download server, `sha256`, `size`). It is compiled into PhoeCord and the app reads it from `main` as well, to compare it with the build on the PC. If a build with a table is ever added, take the values from Discord's updater, never from a mirror. The URL must be `https://` on `dl.discordapp.net` or `dl2.discordapp.net` (or a subdomain of them), or the whole file is refused. Bump it only together with signature tables for that build.

## Where the loader looks

First the tables compiled in from this folder (`phoecord_loader::signatures::BUILTIN`), then `%LOCALAPPDATA%\PhoeCord\signatures\*.toml` on top: files are read in name order and a table there replaces a compiled-in or earlier table with the same build key. A missing folder is fine (the compiled-in tables alone). A file that does not parse is skipped and logged; the rest still load.

## Hot-fix: a new client build

The loader reads the folder at every client start, so a new table needs no new DLL.

1. Find the signatures in the new build and write them under its build key.
2. Check them: `phoecord check <client exe> --signatures <folder>` must exit with code 0.
3. Give users the file (a table that ships with PhoeCord goes into `phoenix.toml` instead).
4. Users run `phoecord signatures install <file or folder>` and restart Discord.

`signatures install` checks every file first and writes nothing if one does not load, holds no signature, has an empty build table or is not `*.toml`; all files are written under temporary names first and only then renamed into place. It replaces a file of the same name and warns when a file that is read later defines the same build. `phoecord signatures list` shows what is installed. `phoecord uninstall` removes the files it added; a file you had put there yourself stays, even after it was replaced.

## Format

```toml
# signatures/example.toml
[build."0.0.123"]
theme_palette  = { aob = "48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? 48 8B D8", rip = 3 }
message_render = { aob = "40 53 48 83 EC 20 48 8B D9 E8" }

# Same version number, a specific hotfix build: key = "<version>+<.text SHA-256 prefix>"
[build."0.0.123+9687f167"]
theme_palette  = { aob = "..." }
```

- **Build key.** `"<version>"` is the file version of the client exe (`a.b.c.d` from its version resource). `"<version>+<hex>"` additionally requires the lowercase hex SHA-256 of the exe's `.text` section to start with `<hex>` (at least 8 digits). The hash form wins over the plain form when both match. The loader logs both values at start (`%LOCALAPPDATA%\PhoeCord\loader.log`).
- **Entry name.** Free-form, one per function; the feature that uses it asks for it by name.
- **`aob`.** Hex bytes separated by spaces; `??` (or `?`) matches any byte. A pattern of only wildcards is rejected.
- **`rip`** (optional). Byte offset inside the match of a 32-bit RIP-relative operand. The result is the address that operand points to (`match + rip + 4 + rel32`), instead of the match itself. For `48 8D 0D ?? ?? ?? ??` (`lea rcx, [rip+disp]`) the operand starts at byte 3, so `rip = 3`.
- Unknown keys in an entry are an error, so typos do not silently disable a signature.

## Uniqueness

A signature counts as found only if it matches **exactly once** in the client's `.text`. Zero matches and several matches both disable only the feature that needs it; the loader logs which one happened. Anchor signatures on strings and on calls into GPUI crates rather than on code the compiler inlines differently from build to build.

## Checking a build

`phoecord check <path to the client exe> [--signatures <folder>]` reads the exe from disk, without running it, picks the table for its build and prints every signature as found (with its RVA), missed or ambiguous. The folder defaults to `signatures` under the current directory; pass `%LOCALAPPDATA%\PhoeCord\signatures` to check what the loader would use. The exit code is 0 only when a table matches, it is not empty, every signature resolves and every file in the folder loads.

## Results

Resolved addresses are RVAs (relative to the exe's module base). The loader adds the base of the running process.

## Builds without a table (Discord 2.0.x Stable and Canary)

A build no table names still gets every target the structural locators find (`crates/phoecord-sigs`, `phoecord sigs <exe>`): the in-process transport's, the view renders (`locate::views`), and the table names of `phoecord_sigs::table` (GPUI element builders, the text input, the dismiss stack, the settings layer, header, title and sidebar, the member row builder, the message menu's push, anchor and build call, and more as they are added). Each of those was checked on 0.1.0.2498 to give the same RVA as this table. The struct layouts the hooks read (switch row, settings page byte, text input size, menu record size, sidebar row closure) are decoded from the code too (`table::Layouts`), so the hooks' per-build tables fall back to them on such a build.

`phoecord sigs` prints the layouts and the table names after the locators ("Struct layouts the hooks read", "Signature-table names found structurally: N of M"); the daily build watch posts the same output. With `[phoenix] gate_only = "auto"` a build without a table starts with every hook when the transport and the settings layouts are found (`phoecord_loader::check::structurally_ready`), and gate-only otherwise.

Per-build results: the issues the build watch opens, and [`docs/RUNBOOK.md`](../docs/RUNBOOK.md) §3h.

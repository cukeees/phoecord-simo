# Phase 3: spec

Checked against code: `866fed6a`, 04.12.2026.

**Plan:** [`plan.md`](plan.md) · **Ledger:** [`ledger.md`](ledger.md) · **For people:** [`../README.md`](../README.md)

## 1. Goal

At the end of Phase 3, PhoeCord's setup holds PDSTheme's full functionality ([github.com/PrikolProvider/PDSTheme](https://github.com/PrikolProvider/PDSTheme), MIT), credited in the program and on the site:

1. A **themes tab** in `phoecord-installer-gui` with PDSTheme's six editors (general, typography, colours, background, shapes, effects) and a live Discord preview.
2. PDSTheme's **CSS generator**, its **8 presets** and its **palette randomizer**, in Rust.
3. **`.pds.json` projects** read and written, compatible with files saved by PDSTheme.
4. A **background image** embedded in the CSS, **custom CSS** on top, **CSS export**.
5. The result **saved as a PhoeCord theme**: CSS on Electron clients; on Phoenix, the values mapped onto the 2.3.1 token palette, and what has no token drawn where 3.1.4 makes it possible, otherwise marked Electron only.
6. **Credits**: PDSTheme's MIT notice in `NOTICE` and `LICENSES/`, a line in the setup's Credits section, a `THANKS` entry on the site (en + ru).

## 2. What exists today

| What | Where | State |
|:---|:---|:---|
| Setup (egui) | `crates/phoecord-installer-gui/src/` | tabs: install, plugins, catalog, settings; its own theme and font |
| Credits section | `crates/phoecord-installer-gui/src/tabs/settings.rs` | the repository link alone (owner, PR #66 review) |
| Theme engine (Phoenix) | `crates/phoecord-loader/src/theme/` | `theme.toml` → GPUI palette, token table, Vencord theme import where it translates |
| Built-in themes | `themes/` | `default`, `light`, `high-contrast` |
| Site credits | `site/src/lib/credits.ts` | en + ru |
| PDSTheme upstream | Python + PySide6 / QML | `pds/cssgen.py` (~1,500 lines), presets, randomizer, QML editors |

## 3. What Phase 3 adds

### 3.1 PDSTheme in the setup

- The theme core is a Rust module of the setup (or a small crate if the CLI needs it too): a project model matching `.pds.json`, the CSS generator, presets and randomizer. Its CSS output for a given project matches PDSTheme's for the same project.
- The themes tab is egui: the editors write the project model, the preview redraws from it.
- Saving writes a PhoeCord theme: the CSS for Electron clients and a `theme.toml` of tokens for Phoenix. Values with no token are listed in the tab as Electron only.
- 3.1.4 finds, in Phoenix, how to draw what has no token (blur, background image, colours outside the palette), or answers that it cannot be drawn.
- Ported code carries a header naming PDSTheme, PrikolProvider, the source file and MIT.

## 4. What is not in Phase 3

- Bundling Python, PySide6 or Qt.
- ~~PDSTheme's UI sounds while their licence is unknown.~~ They are MIT (ruling 2026-12-04) and ship with the themes tab.
- PDSTheme's JetBrains Mono Nerd Font (the setup has its own font).

# 2.3.13 user names probe, v4 (jinjer, 2026-12-03)

A read-only live probe for task 2.3.13. It walks what `RowView` (chat) and `MemberRowView` (member list) render and finds the names PhoeCord learnt from the gateway.

## What the runs found (recon #8, Nanda, 2026-12-03)

- **Author's name** in `RowView`: element `vt+0x14999a00`, an inline `SharedString` at `+0x10` (all three runs).
- **Mention**: plain `@name` text inside a longer `SharedString` (`vt+0x166ffe50 +0x130` in v2), not a separate element.
- **Author's id**: `RowView +0x120 -> +0x18 -> +0x130`, in 35 of the 60 rows checked (v2).
- **Colour**: the model knows role colours (234 users), but none was found near a name. The v2 matches came from white and grey role colours, which match the UI's own colours everywhere.
- **`MemberRowView`**: `out` held no element tree (`root=not-an-element nodes=0` on every row).

## What the v3 run found

- **Author chain:** `ok=10 miss-with-name=0`, all misses rows without a name header. Settled.
- **`MemberRowView`:** its `out` holds an `AnyElement` at `+0x40`, not at `+0`; through it, the name is at `vt+0x16725590 +0x350`.
- **Colour, member list:** the same place, the name's parent (`vt+0x1643a9c0`) `+0x68 -> +0x2d8`, held the role colour for three users with different colours.
- **Colour, chat:** one lead, the name leaf's grandparent `+0x20 -> +0xe0`, seen for one author only (v3 logged each place once).

## What v4 asks

1. **The two colour leads, read directly** at every name (`cand=…=#rrggbb(model|not-model)`): in chat, the leaf's grandparent `+0x20 -> +0xe0`; in the member list, the name's parent `+0x68 -> +0x2d8`.
2. **Which colour matched** in each `role=[…]` hit (`=u32-rgb#rrggbb`), and each place is logged for up to 8 users, not once.
3. **What the name element holds** (`leaf-shape`, once per element, no values): whether anything besides the name depends on its length (text runs, a cached layout). ShowMeYourName now rewrites the chat name in place (branch `feat/user-names-2-3-13`, `hooks::chat_name`), so this decides whether that is safe.

Kept from v2:
- strings in every form (`SharedString`, `String`, `&str`/`Box<str>`, `Arc<str>`);
- `@name` inside a text (`@nick~`) and raw `<@id>`;
- element words equal to a known user id;
- the model's colours per name (`model=[…]`);
- the `diag` and `calls` lines.

**No text read from the client goes to the log.** The log holds only vtable RVAs, offsets, forms, kinds of name, user and message ids, counts and colours. Each finding is logged once (at most 700 `NPROBE` lines). Each view instance is walked at most 3 times. It only reads (`ReadProcessMemory`, no fault).

Files:
- `names_probe.rs` goes to `crates/phoecord-loader/src/hooks/`.
- `entry-and-mod.patch` registers the probe and wires `names_probe_surface` into `entry.rs`. It adds the probe-only readers and the message → author map to `phoecord-plugins/src/names.rs`, and the history read to ShowMeYourName. Since v4 it also keeps ShowMeYourName's chat rewrite off while `PHOECORD_RE_NAMES=1`, so the probe sees the client's own names.

Tested on fake memory (7 tests, clippy clean). Not run on Phoenix yet.

## How to run (Windows, Phoenix 0.1.0.2208)

1. Check out jinjer's branch `feat/user-names-2-3-13` (`2146fcd6` or later). Copy `names_probe.rs` to `crates/phoecord-loader/src/hooks/` and run `git apply entry-and-mod.patch`. Not for commit.
2. In `config.toml`, set `[plugins.show_me_your_name] enabled = true`. It records the message authors.
3. Run `cargo build --release -p phoecord-loader -p phoecord-cli`, then copy `target/release/phoecord_loader.dll` to `target/release/version.dll`.
4. Set `PHOECORD_RE_NAMES=1`, then run `target/release/phoecord.exe launch --channel phoenix --also-inject <the reference mod dll>`.
5. In Phoenix, the same as the v2 run:
   - open a server channel **fresh** and scroll up;
   - send two or three messages, **two of them in a row** (so a row without a name header appears), and one that mentions someone with a **colourful** role (not white or grey);
   - open the member list and scroll it;
   - open a DM.
6. Post the `NPROBE` lines in recon #8.
7. **Optional, a short second run of the feature itself:** the same build without `PHOECORD_RE_NAMES`. In a server channel, an author with a server nickname should read `username (Nickname)`; `loader.log` says `names: ShowMeYourName on the authors of message rows`. Say whether it shows, and whether anything looks wrong (cut text, overlap, a crash).

## Reading the output

- `MessageRow author-tally rows=R known=K chain(+0x120->+0x18->+0x130): ok=A miss-with-name=B miss-without-name=C [...]`:
  - if `B` is 0 and every miss is a row without a name, the chain is the author for every row that draws a name, which is all ShowMeYourName needs.
- `MessageRow author-chain miss msg=… author=… name-at-leaf=yes|no chain-gave=… author-at=[…]`: one miss, what the chain gave instead, and where the author's id is in that row.
- `MemberRow out-shape root=… [img+0x… heap n=… 0 …]`: what `MemberRowView`'s output is made of.
- `MemberRow tree root=*out vt+0x…|out-data …`, `MemberRow miss …`: what the walk found from there.
- `… name=… model=[…] role=[upN+off=form, upN+a->+b=form, up0+a->+b->+c=form]`: where a colourful role colour sits near the name.

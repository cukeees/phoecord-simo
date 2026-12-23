# 2.3.3: the settings page value, static (ken, 2026-11-28)

Phoenix 0.1.0.2208, `Discord.exe` read from disk only (capstone, `tools/x86.py`); the client was not run. Answers recon #3: why the probe saw nothing, and where the page value is.

## The render's arguments

User settings section render `0x0010e06a` (`.pdata` end `0x1110d0`):

- `rcx` = output (sret), kept in `rsi`, later `[rbp+0x858]`
- `rdx` = `&mut UserSettings` (the view's own state), kept in `r15`
- `r8`, `r9` = kept in `[rbp+0x830]`, `[rbp+0x790]`
- stack arg 5 (`[rbp+0x8e8]`) = the `Context`: `[cx]` is the `App`, `[cx+8]`/`[cx+0xc]` the entity id

## The page value

**`byte [self + 0x61f]`** is the page selector. At `0x10e64a` the render does
`movzx eax, byte [r15+0x61f]` and jumps through the table at **`0x132e9174`** (30 entries, values 0..29).
**`byte [self + 0x620]`** is the value of the last render: when it differs, the render rebuilds (`0x10e641`, `0x10e775` stores the new one).

The second probe read 16 words of `rdx` (0x80 bytes), so it never reached `0x61f`. The page value is not an argument. It is a field deep in `self`.

Separately, at entry `0x10a12f(out, self, *cx)` reads the entity `self+0x210/0x214` (a `discord_desktop_shared::selectors::Model<…>`, through `App`'s entity map at `app+0x28`, `0x876ffb0`, a type-id check) and copies out a 0x50-byte niche-encoded enum (`0x172a7a`: tag = word 0, top bit set → variant `word0 ^ 1<<63`, else the dataful variant 1; values up to `0xc`). It is compared with the cached copy at `0x10e237` (table `0x132e9140`). This is the selector's route value, used to decide whether to rebuild, not the page switch.

## Page values (from the `*-loading` placeholder each case reaches)

Found by walking each jump-table case's branches up to the joins `0x110f42`/`0x1110ce`/`0x11044f`:

| value | case | page (placeholder id) |
|--:|:--|:--|
| 1 | `0x10f5cd` | account (`account-loading`) |
| 2 | `0x10f224` | data & privacy (`privacy-loading`) |
| 3 | `0x10f3f6` | messaging (`messaging-loading`) |
| 5 | `0x10f91c` | MFA (`mfa-page`) |
| 7 | `0x10f4dc` | family center (`family-center-loading`) |
| 8 | `0x10ff25` | notifications (`notifications-loading`) |
| 10 | `0x10fdf6` | voice (`voice-loading`) |
| 11 | `0x10ece1` | appearance (`appearance-loading`) |
| 12 | `0x10ee9d` | accessibility (`accessibility-loading`) |
| **16** | `0x10e850` | **developer**: builds the Developer Mode switch (`set-devmode`, `DEVELOPER_MODE`) |
| 20 | `0x10f80d` | overlay (`overlay-loading`) |
| 21 | `0x10fa62` | experiments (`experiments_setting`) |
| 22 | `0x110029` | build overrides (`build-overrides-loading`) |
| 23 | `0x110296` | developer options (`developer-options-loading`) |
| 25 | `0x10f07b` | nitro (`nitro-loading`) |
| 26 | `0x1103ff` | guild boosting (`guild-boosting-loading`) |
| 27 | `0x10e804` | subscriptions (`subscriptions-loading`) |
| 28 | `0x110367` | gift inventory (`gift-inventory-loading`) |
| 29 | `0x1103b3` | billing (`billing-loading`) |

Not labelled statically: 0, 4, 6, 9, 13, 14, 15, 17, 18, 19, 24 (no placeholder string on their path).

## Confirmed live (2026-11-29)

Ran the probe past the account screen (the reference mod `--also-inject`, owner OK), clicked Account, Notifications, Data & Privacy, Messaging Permissions and back to Account: `page=` matched this table exactly (1, 8, 2, 3, 1 in that order), reproducible on a second visit to Account. `prev` does not reliably carry the last page's value across a top-level category change (saw `prev=255` switching from Notifications to Data & Privacy, not `8`) — read `page` only, not `page != prev` as a change signal. Full log in `phoecord-recon` issue #3.

## Next (ken's)

On page 16 (developer), append PhoeCord's `Page` to the section's output after the Developer Mode switch. That needs the ABI of `div` / `switch` / `Div::child` at the switch's call sites (`0x10e850`…, `0x8457500`, `0x84600f0`, `0x8460490`). A PhoeCord entry of its own in the sidebar would need `SidebarView` too.

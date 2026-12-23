# 2.4.15: ClientTheme, FixCodeblockGap, NoMosaic (Phoenix 0.1.0.2208)

meeeooooowwwwwww, 2026-12-07. Offline only (no live run). Addresses are RVAs on
0.1.0.2208; the other builds were not checked.

## ClientTheme: no RE needed

The structural theme hook of 2.4.20 (`hooks/mana_theme.rs`) already copies the
client's own colour table before it writes a theme. ClientTheme recolours the
greys of that copy. A grey is a token whose RGB spread is at most 24. Each grey
keeps its lightness offset from the client's `chat-background`. This is
Vencord's formula, applied to palette tokens instead of `--neutral-*` CSS
variables. Nothing is read at a new offset.

## FixCodeblockGap: chat markdown is native code, with no regex to patch

- Vencord patches Discord's code block regex. That regex is not in the binary:
  searches for `a-z0-9_+`, `[a-z0-9_+\-.#]` and `\n*```` found nothing.
- The `fenced_code_block_start` and `..._trailing_infostring_characters`
  regexes at 0x1713c46f belong to a syntax highlighter's Markdown grammar, not
  to the chat parser.
- `FencedCodeBlock` / `IndentCodeBlock` (0x174fef8f, Debug fn 0x1044eab0) are
  pulldown-cmark's internal `ItemBody` names.
- Chat markdown is Discord's own parser. Its rule kinds sit in one enum-set name
  list: `...MaskedLink DetectedLink AutoLink ContactLink UserMention ...
  StaticMention Timestamp CodeBlock Code DoubleCode BoldAsterisk ...`
  (0x1673a491, 0x175484f9). Its AST has `CodeBlock{lang}` and `BlockQuote`
  (0x16b3dcf8, fn 0xc315be0).
- The port therefore removes the line break from the message text
  (`fix_codeblock_gap.rs`).
- **Open for 2.5.1:** whether Phoenix's parser shows the gap at all, and that
  text right after a closing fence starts a new line under the block, as it
  does on the web.

## NoMosaic: not found offline

Leads:

- `chat\mosaic.rs` has one panic location, line 143, at 0x1391a5f0. It is used
  at 0x421b60f in fn 0x421b5c8, a height computation over a list of items with
  stride 0x2c0. The only direct caller is 0x421b5a2 (in fn 0x421b574), whose
  callers lead into generic code: 0x55ddf3e → 0x55ddb3c → 0x2ff371b.
- `mosaic-item` (0x14a55d80):
  - fn 0x54d3fe7 draws the grid cells. It reads the corner radii (3 inner, 8
    outer) from 0x14a4c6d8 by first/last row and column, over items with
    stride 0x2d0. Its caller is fn 0x5848424.
  - fn 0x563ae64 is `media-tile-{}-{}`, called from 0x54d3d63 and 0x5628b67.
- `mosaicclip-message-notice` (0x14a5df4d) is used in fn 0x5628b67 and in the
  embed renderer fn 0x5644de0. Those are embed images, not attachments.
- fn 0x46bfd07 builds an attachment's image source. It looks at `video/`,
  `image/gif`, `image/webp` and `image/png` content types; it is not the mosaic
  decision.
- `MosaicImageComponentForMessageAttachment` (0x13919315) and
  `MosaicAttachmentRights` (0x172c1af7, fn 0xf362c24) have no direct code
  references.

**Not found:** the place that sorts a message's attachments into the mosaic
(Vencord's `"IMAGE"===t||"VIDEO"===t||"CLIP"===t`) and the full-width choice
(`useFullWidth`). Finding them needs a live probe:

1. Break in 0x421b5c8 and 0x54d3fe7 on a message with two images and one file.
2. Walk the stack to the function that builds the item list from the message's
   attachments.

## NoMosaic on 0.1.0.2498: found with a live probe (2026-12-07, evening)

The installed Phoenix updated itself to 0.1.0.2498 between the runs. The two
earlier probe runs used 2208 addresses: the first saw no hits, the second was
stopped before any hit. A probe with byte-checked sites, retargeted to 2498,
was then run on the test account in the sandbox, with messages that hold
several images. The probe source is in `probes/2.4.15-mosaic/`.

In 2498 the mosaic is in the chat-model crate:
`discord-desktop-chat-model\src\mosaic.rs`. Its one panic location, line 143,
is in fn 0x7739451.

Stack on 2498, innermost first:

```text
0x7739451  height closure (mosaic.rs:143)
0x77393fd  ← its caller
0x78e7ad4  grid rows of a multi-item mosaic
0x79f5a43  the message's mosaic element (returns the element or null)
0x79f70da  ← reached through a thunk at 0x7ae09c0
0x76b27db  ← further up, the message accessories render (not read yet)
```

The tiles hang off the same parent:

```text
0x79f5a43 → 0x767efc6 → … → 0x77af92d (`media-tile` caller) → 0x79f6b31 (`media-tile-{}-{}`)
```

`0x79f5a43(rcx, rdx = mosaic model, r8 = window/app)`:

- The items are a Vec at `model+0x00`: cap at +0x00, ptr at +0x08, len at
  +0x10. One item is 0x2c0 bytes.
- `len == 0`: no element, unless `model+0x28` or `model+0xa3` is set.
- `len == 1` (0x79f5af3): the single-item path.
  - 0x78e7fe3 gives the item's natural size.
  - The full-width choice is made from `item+0x2ba` / `item+0x2b6`,
    `model+0x9e` and 0x78e7a7b returning 2. It picks the width constant at
    0x12ae7ea0 or the one at 0x12ae7bc0. This is Vencord's `useFullWidth`.
- `len > 1`: 0x78e7ad4 lays the items out as grid rows (writes rows to
  `[rbp+0x260]`). Then 0x767efc6 builds the tiles and 0xd31b015 adds them as a
  child of the container. The container is built at the start from
  0x77318b0 (`div()`) and style calls.

No video was opened: the video component 0x7a26b4b got 0 hits. The image
source fn 0xbf1135c got 4.

Ways to port NoMosaic, none written yet:

- Detour 0x79f5a43. When `len > 1`, call the original once per item with
  `len = 1`, and stack the results in a column with the client's own
  `div()` / `child`. This needs a live check that no element keeps the model
  past the call.
- Find where the chat model puts attachments in the mosaic (Vencord's
  `IMAGE/VIDEO/CLIP` test). Not read yet.

## NoMosaic: ported and run (2026-12-09)

The first way above is written: PhoeCord's structural locator `mosaic`
(`crates/phoecord-sigs/src/locate/mosaic.rs`) and the loader detour
`hooks/no_mosaic.rs`. The locator finds, as RVAs:

| Build | mosaic | child | items (ptr/len) | stride |
|:--|:--|:--|:--|:--|
| 0.1.0.2208 | 0x5628b67 | 0x41e1ce0 | +0x8/+0x10 | 0x2c0 |
| 0.1.0.2498 | 0x79f5a43 | 0xd31b015 | +0x8/+0x10 | 0x2c0 |

On 2208 the mosaic function is the 0x5628b67 of the offline notes (it uses
`mosaicclip-message-notice` and calls `media-tile-{}-{}`), so that note's
"embed images" reading was wrong.

Run on 0.1.0.2498 (test account, sandboxed config and data, the reference mod's
`phoenix.dll`, no probe): the log shows `no_mosaic: patched`. A message with
several images shows them one under another, each at its own size. The
client stayed up and the log shows no errors.

Still open: the place that sorts attachments into the mosaic, the video path
(`inlineVideo`) and the full-width choice.

# 2.3.8: picture URL builders, calling convention and result (RE, 2026-11-29)

Static only (`Discord.exe` 0.1.0.2208 from the signed installer; objdump). Phoenix not run. RVAs. By buslan07, on Nanda's word of 2026-11-29 ("you do it"), relayed by buslan07. Everything below is a reading of the disassembly; none of it was seen live.

## Common shape

Windows x64. `rcx` = out `*mut String` (`{cap @0, ptr @8, len @0x10}`, written by the callee, `rax` = `rcx` on return); `rdx` = the media config (`byte [cfg+0x6c]` chooses between the two base URL variants; the decoration builder reads `byte [cfg+0x6d]`). The result is a `format!` `String`, so it is owned by the client's allocator: a replacement must allocate with `rust_alloc` and free the old buffer with `rust_dealloc`.

| Function | `r8` | `r9` | stack 5 (`[rsp+0x28]` at entry) | stack 6 | stack 7 | stack 8 |
|:---|:---|:---|:---|:---|:---|:---|
| avatar `0x79e6171` | user id (u64) | hash ptr, **null = default avatar** | hash len | discriminator ptr (null if none) | discriminator len | options ptr |
| default avatar `0x79e6f51` (called by it) | user id | discriminator ptr | discriminator len | | | |
| user banner `0x79e6313` | user id | hash ptr | hash len | options ptr | | |
| guild banner `0x79e664c` | guild id | hash ptr | hash len | size (4 bytes, by value) | bool | |
| channel icon `0x79e64af` | channel id | hash ptr (tested for null) | hash len | options ptr (see below) | | |
| guild icon `0x79e5a61` | guild id | hash ptr | hash len | size | bool | |
| decoration preset `0x79e860e` | asset ptr | asset len | options ptr | | | |

The default avatar index is computed there as `discriminator % 5`, else `(id >> 22) % 6`, which confirms the avatar row. For the channel icon the two stack slots sit 0x20 higher in its frame than in the others (`[rbp+0xb0]`, `[rbp+0xb8]` with a larger frame); the order is hash len, then options.

## Options and the shared formatter

`0x79ea54c(out, cfg, paths, hash_ptr, [hash_len], [options], [flag], [flag])` builds the final URL for avatar, banners and icons (also reached from `0x79e76a0`, `0x79e8335`, `0x79e91bd`, `0x79e9489`, `0x79e95ab`). `paths` = two `&str` (one per base variant, chosen by `cfg+0x6c`).

Options record: `+0` u32 size, `+4` f32 scale (`0x79e1263`: `size * scale`, then rounded up to an allowed size by `0x79f6816`, cap 0x1000), `+8` byte: animation allowed (an animated hash then gives `.gif`), `+9` byte: set to 1 by the builders when `cfg+0x6c == 1` (webp).

## `size=` appenders

`0x79f54cf` takes the URL as `&str` (`rdx`, `r8`) and splits it at `#` and `?` before appending; two callers (`0x79e8ab1`, `0x79e9f80`). `0x79f6aeb` has one caller (`0x907a7cb`). Their output records are not read further: they matter for 2.3.9 only.

## For the hook (next step)

USRBG: detour the user banner builder; when plugin data has a banner for `r8`, replace the returned `String`. Note the callers only ask for a banner when the profile has a hash, so a user without one may never reach the builder: that needs a live look. Decor: the decoration builder gets the asset, not the user id, so the mapping has to be made where the asset is chosen (or by handing the client a made-up asset id).

# 2.3.16 VolumeBooster: the slider maximum and the other 200 % ceilings (RE, 2026-11-28)

Static only (`Discord.exe` 0.1.0.2208, taken from the Discord-signed installer, SHA-256 of `.text` `0bf45c6e4468…`; objdump and small byte scans). Phoenix not run. All addresses are RVAs. By buslan07, on Nanda's word as relayed by buslan. "Means" below is a reading of the disassembly.

Every place reads the shared `f32` 200.0 at `0x132cde14` through a RIP-relative operand (instruction + `disp32`, 8 bytes).

## Patched in the public PR (identified with reasonable confidence)

| Site | Instruction | In function | What it is | Why believed |
|:---|:---|:---|:---|:---|
| user clamp | `0x6d59c7a` movss xmm6 | `0x6d59b20` | already in the 27.11 note | note |
| stream clamp | `0x6d5b88a` movss xmm6 | `0x6d5b730` | already in the 27.11 note | note |
| voice driver clamp | `0xd943353` movss xmm6 (then `minss`; NaN gives 100) | `0xd9432ea` | stores a keyed local volume in a map at `+0x1080` (`0xb88642e`) and sends it on | only caller `0xc0b4d30` in `voice/src/call/driver.rs` |
| menu slider max | `0xe254953` movss xmm2 | `0xe254876` | `0x8c98f40(out, min = 0, max = 200, value)`, then step 1.0 | only caller `0x38f1ed0`, which holds "User Volume"/`USER_VOLUME` and "Stream Volume"/`STREAM_VOLUME` and `voice-panel-slide` |
| stream button drag | `0x393f6ce` mulss xmm6 | `0x393f61e` | clamped 0..1 position times 200 | `voice/stream_volume.rs` |
| stream button fill | `0x393f956` divss xmm0 | `0x393f790` | value / 200 | same file |
| stream button keys | `0x3942416` minss xmm6 | `0x39422ee` | value + step, at most 200 | same file |

`0x8c98f40` is the generic range constructor (38 call sites; max in `xmm2`). The 100-max sibling of `0xe254876` is `0xe254c00`.

## Found, not patched: not identified well enough

A further limit after the driver would make a raised volume inaudible, so check these first if the live test shows it.

- Audio-side conversion leaves without unwind entries: `0xe2dfba6` = NaN → 1.0, else `clamp(v, 0, 200) / 100`; its load is `0xe2dfbc6`. Called from `0xec056c0`, `0xec0f890`, `0xec0ffa0`, all in vtables (`0x163801c8`, `0x170d9098`, `0x170d90c8`). Which of them takes a user's volume, and which the output device volume, is not read.
- `0xe2dfbdb` = `clamp(v, 0, 200)` (load `0xe2dfbfb`), reached from voice commands and device code (`0x7094fb0`, `0x7099330`): looks like the global device volumes.
- `0x5998dff` in `0x59987ad`: clamp reached from `discord-desktop-platform/src/prefs.rs`: a stored setting being read; which one is not read. If it is a user's volume, a raised value is cut to 200 after a restart.
- `0xbe2c21c` in `0xbe2c1da`: two values with the same NaN → 100 clamp, reached from `client/src/ops/voice.rs`.

Not followed: whether the value above 200 is sent to Discord's settings sync.

## Live checks (buslan)

With `[plugins.volume_booster] enabled = true`, `multiplier = 4`, in a call with a second account:
1. The user menu's volume slider and the stream button's slider reach 800 %.
2. At 400 % the other side is audibly louder than at 200 % (if not: `0xe2dfbc6` first).
3. The value survives reopening the menu, and a restart (if not: `0x5998dff`).

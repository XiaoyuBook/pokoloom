# Upstream Provenance

The crates `crates/video_hub` and `crates/vision_ops` were initially imported verbatim from:

- **Repository**: `https://github.com/XiaoyuBook/auto-poke-rng`
- **Branch / Commit**: `main` @ `d7f012d0f3cec3446b306a6f8b27635f5cc0acb7`
- **Upstream Author / Copyright**: `xiaoyu` (`XiaoyuBook`)
- **License**: `GPL-3.0-or-later` (preserved in root `LICENSE` and workspace `Cargo.toml`)

In accordance with PokoLoom Issue #8 and Issue #15:
- The initial import commit contains an unmodified verbatim copy of `crates/video_hub` and `crates/vision_ops` from `d7f012d0f3cec3446b306a6f8b27635f5cc0acb7`.
- All subsequent trimming (removing OCR / `oar-ocr` / `ort` / DirectML and EasyCon `image_label`) and PokoLoom-specific extensions are made in separate follow-up commits.

## Issue #19: input_port

Only `crates/controller_port/src/serial.rs` from `XiaoyuBook/auto-poke-rng`
at `d7f012d0f3cec3446b306a6f8b27635f5cc0acb7` (xiaoyu, GPL-3.0-or-later)
was imported verbatim as `crates/input_port/src/serial.rs` in the initial import
commit (Git blob `13a125f01a57e63352a4078ef3480ede01d58925`). Transport adaptations
follow separately. The TwinJoy driver and simulator are original implementations
based on the public v1.7 serial protocol and Issue #19, not firmware source.

The second phase (`port.rs`, `worker.rs`, `sim/transport.rs`, `bin/pokoloom-input.rs`) is
original code. No further upstream files were imported; `controller_port`'s worker was not
copied. `serial.rs` additionally states RTS and DTR as inactive after opening the port. Its
line reading was removed later: each device splits the raw bytes itself.

## Issue #27: input_port EasyCon core

Only `crates/controller_port/src/protocol.rs` from `XiaoyuBook/auto-poke-rng`
at `d7f012d0f3cec3446b306a6f8b27635f5cc0acb7` (xiaoyu) was imported verbatim as
`crates/input_port/src/easycon/protocol.rs` in the initial import commit (Git blob
`8807a4b416211781747c61621626bfbb529af4fc`). The upstream `LICENSE.txt` and
`crates/Cargo.toml` at that commit both declare GPL-3.0-or-later; GitHub's API
reports the short license notice as "Other". Follow-up commits changed:

- Kept: the 7-bit report packing and decoding, button and hat order, baud order,
  hello bytes. From `tests/easycon.rs`, the neutral and all-buttons byte literals
  and the formulas for single buttons and hats. The per-name wire values are
  written by hand and were checked against `EasyConNS/EasyCon` at
  `76cdb216d00fc5e0fb8510dede85390a6c5f3d40` (GPL-3.0).
- Dropped: blocking serial exchange, error mapping, polar stick conversion, serde
  and specta derives, the controller thread, keyboard channel, recording and mock.
- Rewritten: pad types (`pad.rs`), session reducer and simulator. The upstream
  controller sent only a hello after reconnecting, leaving a key held from before
  the disconnect; every connection here writes neutral before and after the hello.

Board behavior in the simulator follows the public protocol notes in
`EasyConNS/Protocol` at `7c8eac3403f014222830c8fb573c3175e005aa72` (Unlicense) and was
cross-checked against `EasyConNS/EasyMCU_AVR` at
`7073404c237f6a3fcca10d8c13d2836a7208403f` (GPL-3.0). No firmware source was copied.

## Issue #23: pc_input and the floating gamepad

`crates/pc_input`, `apps/desktop/src-tauri/src/pad.rs` and `packages/virtual-gamepad` are original
code. The form of the floating gamepad follows the virtual controller of `EasyConNS/EasyCon` at
`76cdb216d00fc5e0fb8510dede85390a6c5f3d40` (GPL-3.0): a small window that stays on top and only
shows what is pressed, a global keyboard mapping, and the left, right and middle button gestures
on the window. No code or artwork was copied. The mouse mode has no counterpart there.

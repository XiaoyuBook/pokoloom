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
copied. `serial.rs` additionally states RTS and DTR as inactive after opening the port.

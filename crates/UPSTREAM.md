# Upstream Provenance

The crates `crates/video_hub` and `crates/vision_ops` were initially imported verbatim from:

- **Repository**: `https://github.com/XiaoyuBook/auto-poke-rng`
- **Branch / Commit**: `main` @ `d7f012d0f3cec3446b306a6f8b27635f5cc0acb7`
- **Upstream Author / Copyright**: `xiaoyu` (`XiaoyuBook`)
- **License**: `GPL-3.0-or-later` (preserved in root `LICENSE` and workspace `Cargo.toml`)

In accordance with PokoLoom Issue #8 and Issue #15:
- The initial import commit contains an unmodified verbatim copy of `crates/video_hub` and `crates/vision_ops` from `d7f012d0f3cec3446b306a6f8b27635f5cc0acb7`.
- All subsequent trimming (removing OCR / `oar-ocr` / `ort` / DirectML and EasyCon `image_label`) and PokoLoom-specific extensions are made in separate follow-up commits.

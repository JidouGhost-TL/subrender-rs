# `subrender`

Pure-Rust subtitle parser, software font rasterizer, and deterministic integer YUV420p compositor.

`subrender` is `#![forbid(unsafe_code)]`, has zero C/system dependencies, and compiles cleanly for both native targets and `wasm32-unknown-unknown`.

## Features

- **Bounded subtitle parsers**:
  - **SRT (`parse_srt`, `parse_srt_with_limits`)**: handles UTF-8 BOM, `\r\n`/`\n`/`\r`, comma or dot millisecond separators (1–3 fractional digits), multi-line cues, strict timing-line validation, `O(n)` inline HTML tag stripping (`<i>`, `<b>`, `<u>`, `<s>`, `<font>`), and `{\an1}`..`{\an9}` alignment extraction.
  - **Restricted ASS (`parse_ass`, `parse_ass_with_limits`)**: parses `[Events]` `Format:` and `Dialogue:` lines (resetting column state across sections and rejecting duplicate columns), decodes `\N`/`\n`/`\h`, preserves commas in `Text`, and strips `{...}` override tags in `O(n)` time while preserving `\an1`..`\an9` alignment.
- **Exact integer frame timing**: `Cue::active_at_frame(frame_idx, fps_num, fps_den)` uses 128-bit integer rational math with zero floating-point drift.
- **Versioned `.subrecipe` JSON (`SubtitleRecipe`)**: strict schema (`"subrender.recipe/1"`, `#[serde(deny_unknown_fields)]`) enforcing even YUV420p dimensions, lowercase SHA-256 digests, and [`ParseLimits`].
- **Pure-Rust font rasterizer (`FontRenderer`)**: wraps [`fontdue`](https://crates.io/crates/fontdue) with pre-rasterization layout measurement, off-frame glyph culling, padded outline/shadow masking before frame clipping, tight cropping, and explicit [`RenderLimits`] (font bytes, cue bytes/glyphs/lines, per-glyph and cumulative bitmap budgets, and overlay pixel caps).
- **Deterministic integer YUV420p compositor (`blend_overlay_yuv420`, `blend_overlays_yuv420`)**: supports BT.601 / BT.709 (limited and full range), per-pixel luma blending, single-rounding 2×2 box-filtered chroma blending, full-resolution RGBA pre-compositing for overlapping overlays, and exact `DirtyRegion` pixel and 16-pixel macroblock row bounds (`min_mb_row..=max_mb_row`).
- **Indexed, byte-budgeted frame burner (`SubtitleBurner`)**: uses binary search with prefix-maximum interval pruning (`O(log N + k log k)` for typical non-spanning subtitles, `O(N)` worst case when cues span the entire timeline, preserving input painter order), caches rendered overlays keyed by `(text, alignment, frame_width, frame_height)` under a configurable byte-budgeted LRU policy (or cache-disabled mode), enforces an aggregate per-frame overlay byte budget (`max_frame_overlay_bytes`), and prepares all active overlays atomically before modifying destination planes.

## Example

```rust
use subrender::{
    parse_srt, ColorMatrix, FontRenderer, SubrenderError, SubtitleBurner, SubtitleStyle,
    Yuv420PlanesMut,
};

fn burn_sample_frame(ttf_bytes: &[u8]) -> Result<(), SubrenderError> {
    let cues = parse_srt("1\n00:00:01,000 --> 00:00:03,000\nHello, world!\n")?;
    let renderer = FontRenderer::from_ttf_bytes(ttf_bytes)?;
    let mut burner = SubtitleBurner::new(
        renderer,
        cues,
        SubtitleStyle::default(),
        ColorMatrix::Bt601Limited,
    )?;

    let (w, h) = (640, 480);
    let mut y = vec![16u8; w * h];
    let mut cb = vec![128u8; (w / 2) * (h / 2)];
    let mut cr = vec![128u8; (w / 2) * (h / 2)];
    let mut planes = Yuv420PlanesMut::new(w, h, w, w / 2, &mut y, &mut cb, &mut cr)?;

    if let Some(dirty) = burner.burn_frame_yuv420(60, 30, 1, &mut planes)? {
        println!("Modified macroblock rows: {:?}", dirty.mb_row_range());
    }
    Ok(())
}
```

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or http://www.apache.org/licenses/LICENSE-2.0)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT)

at your option.

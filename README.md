# `subrender`

Pure-Rust subtitle parser, software font rasterizer, and deterministic integer YUV420p compositor.

`subrender` is `#![forbid(unsafe_code)]`, has zero C/system dependencies, and compiles cleanly for both native targets and `wasm32-unknown-unknown`.

## Features

- **Subtitle parsers**:
  - **SRT (`parse_srt`)**: handles UTF-8 BOM, `\r\n`/`\n`/`\r`, comma or dot millisecond separators, multi-line cues, inline HTML tag stripping (`<i>`, `<b>`, `<u>`, `<s>`, `<font>`), and `{\an1}`..`{\an9}` alignment extraction.
  - **Restricted ASS (`parse_ass`)**: parses `[Events]` `Format:` and `Dialogue:` lines, decodes `\N`/`\n`/`\h`, preserves commas in text, and strips `{...}` override tags while preserving `\an1`..`\an9` alignment.
- **Exact integer frame timing**: `Cue::active_at_frame(frame_idx, fps_num, fps_den)` uses 128-bit integer rational math with zero floating-point drift.
- **Versioned `.subrecipe` JSON (`SubtitleRecipe`)**: strict schema (`"subrender.recipe/1"`, `#[serde(deny_unknown_fields)]`) capturing geometry, frame rate, color matrix, styling, and cues.
- **Pure-Rust font rasterizer (`FontRenderer`)**: wraps [`fontdue`](https://crates.io/crates/fontdue) for word-wrapping, glyph rasterization, circular outline dilation, drop shadow compositing, tight cropping, and explicit resource limits.
- **Deterministic integer YUV420p compositor (`blend_overlay_yuv420`)**: supports BT.601 / BT.709 (limited and full range), per-pixel luma blending, 2x2 alpha-weighted chroma blending, and returns exact `DirtyRegion` pixel and 16-pixel macroblock row bounds (`min_mb_row..=max_mb_row`).
- **Cached frame burner (`SubtitleBurner`)**: caches rendered overlays per unique cue text so multi-thousand-frame burns rasterize each distinct cue only once.

## Example

```rust
use subrender::{
    parse_srt, ColorMatrix, FontRenderer, SubtitleBurner, SubtitleStyle, Yuv420PlanesMut,
};

# fn run(ttf_bytes: &[u8]) -> Result<(), subrender::SubrenderError> {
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
# Ok(())
# }
```

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or http://www.apache.org/licenses/LICENSE-2.0)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT)

at your option.

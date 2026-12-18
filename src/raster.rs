use fontdue::{Font, FontSettings};
use serde::{Deserialize, Serialize};

use crate::cue::{Alignment, HorizontalAlign, VerticalAlign};
use crate::error::SubrenderError;

/// Maximum permitted outline thickness in pixels.
pub const MAX_OUTLINE_PX: u8 = 6;

/// Maximum permitted font size in pixels.
pub const MAX_FONT_SIZE_PX: u32 = 512;

/// Maximum permitted absolute shadow offset in pixels.
pub const MAX_SHADOW_OFFSET_PX: i16 = 64;

/// Visual styling parameters for rendering subtitle cues.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubtitleStyle {
    /// Font size in pixels (`1..=512`).
    pub font_size_px: u32,
    /// Straight RGBA color for glyph fill.
    pub text_rgba: [u8; 4],
    /// Straight RGBA color for glyph outline.
    pub outline_rgba: [u8; 4],
    /// Outline radius in pixels (`0..=6`).
    pub outline_px: u8,
    /// Straight RGBA color for drop shadow.
    pub shadow_rgba: [u8; 4],
    /// Drop shadow `(dx, dy)` offset in pixels (each in `-64..=64`).
    pub shadow_offset_px: (i16, i16),
    /// Horizontal safe margin from left/right frame edges in pixels.
    pub margin_x_px: u32,
    /// Vertical safe margin from top/bottom frame edges in pixels.
    pub margin_y_px: u32,
    /// Extra vertical spacing added between consecutive wrapped lines in pixels.
    pub line_spacing_px: u32,
    /// Anchor alignment within the video frame.
    pub alignment: Alignment,
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        Self {
            font_size_px: 28,
            text_rgba: [255, 255, 255, 255],
            outline_rgba: [0, 0, 0, 255],
            outline_px: 2,
            shadow_rgba: [0, 0, 0, 160],
            shadow_offset_px: (2, 2),
            margin_x_px: 24,
            margin_y_px: 24,
            line_spacing_px: 4,
            alignment: Alignment::BottomCenter,
        }
    }
}

impl SubtitleStyle {
    /// Validates all style fields against safe bounds.
    pub fn validate(&self) -> Result<(), SubrenderError> {
        if self.font_size_px == 0 || self.font_size_px > MAX_FONT_SIZE_PX {
            return Err(SubrenderError::InvalidStyle(format!(
                "font_size_px ({}) must be in 1..={MAX_FONT_SIZE_PX}",
                self.font_size_px
            )));
        }
        if self.outline_px > MAX_OUTLINE_PX {
            return Err(SubrenderError::InvalidStyle(format!(
                "outline_px ({}) must be in 0..={MAX_OUTLINE_PX}",
                self.outline_px
            )));
        }
        if self.shadow_offset_px.0.saturating_abs() > MAX_SHADOW_OFFSET_PX
            || self.shadow_offset_px.1.saturating_abs() > MAX_SHADOW_OFFSET_PX
        {
            return Err(SubrenderError::InvalidStyle(format!(
                "shadow_offset_px ({:?}) components must be within -{MAX_SHADOW_OFFSET_PX}..={MAX_SHADOW_OFFSET_PX}",
                self.shadow_offset_px
            )));
        }
        Ok(())
    }
}

/// Configurable resource limits enforced by [`FontRenderer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderLimits {
    /// Maximum allowed video frame width in pixels.
    pub max_frame_width: u32,
    /// Maximum allowed video frame height in pixels.
    pub max_frame_height: u32,
    /// Maximum allowed number of pixels (`width * height`) in a single rendered overlay.
    pub max_overlay_pixels: usize,
}

impl Default for RenderLimits {
    fn default() -> Self {
        Self {
            max_frame_width: 7680,
            max_frame_height: 4320,
            max_overlay_pixels: 4_194_304, // 4M pixels (~16 MiB RGBA)
        }
    }
}

/// A tight-cropped straight-RGBA bitmap positioned within a video frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedOverlay {
    /// X coordinate of the top-left corner in frame space.
    pub x: u32,
    /// Y coordinate of the top-left corner in frame space.
    pub y: u32,
    /// Overlay width in pixels.
    pub width: u32,
    /// Overlay height in pixels.
    pub height: u32,
    /// Straight (non-premultiplied) RGBA pixel data, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

impl RenderedOverlay {
    /// Creates an empty overlay at `(0, 0)` with zero dimensions.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            rgba: Vec::new(),
        }
    }

    /// Returns `true` if this overlay has zero width or zero height.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Validates that `rgba.len() == width * height * 4` without overflow.
    pub fn validate(&self) -> Result<(), SubrenderError> {
        let expected = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| SubrenderError::InvalidOverlay("overlay size overflow".to_string()))?;
        if self.rgba.len() != expected {
            return Err(SubrenderError::InvalidOverlay(format!(
                "overlay RGBA length {} does not match {}x{}x4 ({expected})",
                self.rgba.len(),
                self.width,
                self.height
            )));
        }
        Ok(())
    }
}

/// Pure-Rust software subtitle font rasterizer backed by `fontdue`.
pub struct FontRenderer {
    font: Font,
    limits: RenderLimits,
}

impl std::fmt::Debug for FontRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontRenderer")
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl FontRenderer {
    /// Loads a TrueType/OpenType font from raw bytes using default [`RenderLimits`].
    pub fn from_ttf_bytes(bytes: &[u8]) -> Result<Self, SubrenderError> {
        Self::from_ttf_bytes_with_limits(bytes, RenderLimits::default())
    }

    /// Loads a TrueType/OpenType font from raw bytes with custom [`RenderLimits`].
    pub fn from_ttf_bytes_with_limits(
        bytes: &[u8],
        limits: RenderLimits,
    ) -> Result<Self, SubrenderError> {
        let font = Font::from_bytes(bytes, FontSettings::default())
            .map_err(|msg| SubrenderError::FontLoadError(msg.to_string()))?;
        Ok(Self { font, limits })
    }

    /// Returns the active [`RenderLimits`].
    #[must_use]
    pub const fn limits(&self) -> RenderLimits {
        self.limits
    }

    /// Updates the [`RenderLimits`] enforced by subsequent render calls.
    pub fn set_limits(&mut self, limits: RenderLimits) {
        self.limits = limits;
    }

    /// Word-wraps, rasterizes, outlines, shadows, and tight-crops `text` into a
    /// [`RenderedOverlay`] positioned inside a `frame_width x frame_height` frame.
    pub fn render_cue(
        &self,
        text: &str,
        frame_width: u32,
        frame_height: u32,
        style: &SubtitleStyle,
    ) -> Result<RenderedOverlay, SubrenderError> {
        style.validate()?;

        if frame_width == 0 || frame_height == 0 {
            return Err(SubrenderError::InvalidDimensions {
                width: frame_width,
                height: frame_height,
                reason: "frame dimensions must be non-zero".to_string(),
            });
        }
        if frame_width > self.limits.max_frame_width {
            return Err(SubrenderError::ResourceLimitExceeded {
                what: "frame_width",
                actual: frame_width as usize,
                limit: self.limits.max_frame_width as usize,
            });
        }
        if frame_height > self.limits.max_frame_height {
            return Err(SubrenderError::ResourceLimitExceeded {
                what: "frame_height",
                actual: frame_height as usize,
                limit: self.limits.max_frame_height as usize,
            });
        }

        if text.trim().is_empty() {
            return Ok(RenderedOverlay::empty());
        }

        let margins_x = style.margin_x_px.saturating_mul(2);
        if margins_x >= frame_width {
            return Err(SubrenderError::InvalidDimensions {
                width: frame_width,
                height: frame_height,
                reason: "horizontal margins exceed frame width".to_string(),
            });
        }
        let max_line_width = (frame_width - margins_x) as f32;
        let px = style.font_size_px as f32;

        let wrapped_lines = self.wrap_text(text, px, max_line_width);
        if wrapped_lines.is_empty() {
            return Ok(RenderedOverlay::empty());
        }

        let (ascent, descent, line_gap) = match self.font.horizontal_line_metrics(px) {
            Some(m) => (m.ascent, m.descent, m.line_gap.max(0.0)),
            None => (px * 0.8, -px * 0.2, 0.0),
        };
        let base_line_height = (ascent - descent + line_gap).ceil().max(px) as i32;
        let line_step = base_line_height.saturating_add(style.line_spacing_px as i32);

        // Rasterize each line's glyphs relative to each line's left origin (x = 0) and baseline (y = 0).
        struct PlacedGlyph {
            x: i32,
            y: i32,
            width: usize,
            height: usize,
            bitmap: Vec<u8>,
        }

        struct RasterLine {
            width_px: i32,
            glyphs: Vec<PlacedGlyph>,
        }

        let mut raster_lines = Vec::with_capacity(wrapped_lines.len());
        let mut max_measured_line_w: i32 = 0;

        for line in &wrapped_lines {
            let mut pen_x: f32 = 0.0;
            let mut prev_ch: Option<char> = None;
            let mut glyphs = Vec::new();

            for ch in line.chars() {
                if let Some(prev) = prev_ch {
                    if let Some(kern) = self.font.horizontal_kern(prev, ch, px) {
                        pen_x += kern;
                    }
                }
                let (metrics, bitmap) = self.font.rasterize(ch, px);
                if metrics.width > 0 && metrics.height > 0 {
                    let gx = (pen_x + metrics.xmin as f32).round() as i32;
                    // Baseline is at y = 0; fontdue's ymin is the bottom of the glyph
                    // relative to baseline (positive upward).
                    let gy = -(metrics.ymin + metrics.height as i32);
                    glyphs.push(PlacedGlyph {
                        x: gx,
                        y: gy,
                        width: metrics.width,
                        height: metrics.height,
                        bitmap,
                    });
                }
                pen_x += metrics.advance_width;
                prev_ch = Some(ch);
            }

            let line_w = pen_x.ceil().max(0.0) as i32;
            max_measured_line_w = max_measured_line_w.max(line_w);
            raster_lines.push(RasterLine {
                width_px: line_w,
                glyphs,
            });
        }

        let total_block_height = if raster_lines.is_empty() {
            0
        } else {
            base_line_height + (raster_lines.len() as i32 - 1) * line_step
        };

        // Compute top-left anchor of the text block in frame coordinates.
        let frame_w_i32 = frame_width as i32;
        let frame_h_i32 = frame_height as i32;
        let margin_x_i32 = style.margin_x_px as i32;
        let margin_y_i32 = style.margin_y_px as i32;

        let block_y = match style.alignment.vertical() {
            VerticalAlign::Top => margin_y_i32,
            VerticalAlign::Middle => (frame_h_i32 - total_block_height) / 2,
            VerticalAlign::Bottom => frame_h_i32 - margin_y_i32 - total_block_height,
        };

        let ascent_i32 = ascent.ceil() as i32;

        // Place all glyphs in frame coordinates and determine exact inked bounding box.
        let mut frame_glyphs = Vec::new();
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;

        for (line_idx, rline) in raster_lines.into_iter().enumerate() {
            let line_x = match style.alignment.horizontal() {
                HorizontalAlign::Left => margin_x_i32,
                HorizontalAlign::Center => (frame_w_i32 - rline.width_px) / 2,
                HorizontalAlign::Right => frame_w_i32 - margin_x_i32 - rline.width_px,
            };
            let baseline_y = block_y + ascent_i32 + (line_idx as i32) * line_step;

            for g in rline.glyphs {
                let gx = line_x + g.x;
                let gy = baseline_y + g.y;
                min_x = min_x.min(gx);
                min_y = min_y.min(gy);
                max_x = max_x.max(gx + g.width as i32);
                max_y = max_y.max(gy + g.height as i32);
                frame_glyphs.push((gx, gy, g.width, g.height, g.bitmap));
            }
        }

        if frame_glyphs.is_empty() || min_x >= max_x || min_y >= max_y {
            return Ok(RenderedOverlay::empty());
        }

        // Expand bounding box to include outline dilation and drop shadow.
        let pad_outline = i32::from(style.outline_px);
        let has_shadow =
            style.shadow_rgba[3] > 0 && (style.shadow_offset_px != (0, 0) || style.outline_px > 0);
        let (sx, sy) = if has_shadow {
            (
                i32::from(style.shadow_offset_px.0),
                i32::from(style.shadow_offset_px.1),
            )
        } else {
            (0, 0)
        };

        let pad_left = pad_outline + (-sx).max(0);
        let pad_right = pad_outline + sx.max(0);
        let pad_top = pad_outline + (-sy).max(0);
        let pad_bottom = pad_outline + sy.max(0);

        let canvas_min_x = (min_x - pad_left).clamp(0, frame_w_i32);
        let canvas_min_y = (min_y - pad_top).clamp(0, frame_h_i32);
        let canvas_max_x = (max_x + pad_right).clamp(0, frame_w_i32);
        let canvas_max_y = (max_y + pad_bottom).clamp(0, frame_h_i32);

        if canvas_min_x >= canvas_max_x || canvas_min_y >= canvas_max_y {
            return Ok(RenderedOverlay::empty());
        }

        let canvas_w = (canvas_max_x - canvas_min_x) as usize;
        let canvas_h = (canvas_max_y - canvas_min_y) as usize;
        let pixel_count =
            canvas_w
                .checked_mul(canvas_h)
                .ok_or(SubrenderError::ResourceLimitExceeded {
                    what: "overlay_pixels",
                    actual: usize::MAX,
                    limit: self.limits.max_overlay_pixels,
                })?;

        if pixel_count > self.limits.max_overlay_pixels {
            return Err(SubrenderError::ResourceLimitExceeded {
                what: "overlay_pixels",
                actual: pixel_count,
                limit: self.limits.max_overlay_pixels,
            });
        }

        let mut glyph_alpha = try_alloc_zeroed(pixel_count)?;

        for (gx, gy, gw, gh, bitmap) in frame_glyphs {
            for row in 0..gh {
                let fy = gy + row as i32;
                if fy < canvas_min_y || fy >= canvas_max_y {
                    continue;
                }
                let cy = (fy - canvas_min_y) as usize;
                let dst_row = cy * canvas_w;
                let src_row = row * gw;
                for col in 0..gw {
                    let fx = gx + col as i32;
                    if fx < canvas_min_x || fx >= canvas_max_x {
                        continue;
                    }
                    let cx = (fx - canvas_min_x) as usize;
                    let a = bitmap[src_row + col];
                    let dst = &mut glyph_alpha[dst_row + cx];
                    if a > *dst {
                        *dst = a;
                    }
                }
            }
        }

        // Compute circular Euclidean disk dilation for outline.
        let outline_alpha = if style.outline_px > 0 && (style.outline_rgba[3] > 0 || has_shadow) {
            Some(dilate_disk(
                &glyph_alpha,
                canvas_w,
                canvas_h,
                i32::from(style.outline_px),
            )?)
        } else {
            None
        };

        let rgba_bytes =
            pixel_count
                .checked_mul(4)
                .ok_or(SubrenderError::ResourceLimitExceeded {
                    what: "overlay_rgba_bytes",
                    actual: usize::MAX,
                    limit: self.limits.max_overlay_pixels.saturating_mul(4),
                })?;
        let mut rgba = try_alloc_zeroed(rgba_bytes)?;

        let shadow_src = outline_alpha.as_deref().unwrap_or(&glyph_alpha);

        for y in 0..canvas_h {
            for x in 0..canvas_w {
                let idx = y * canvas_w + x;
                let mut acc = [0u8; 4];

                // 1. Drop shadow (bottom layer)
                if has_shadow {
                    let src_x = x as i32 - sx;
                    let src_y = y as i32 - sy;
                    if src_x >= 0
                        && src_x < canvas_w as i32
                        && src_y >= 0
                        && src_y < canvas_h as i32
                    {
                        let mask = shadow_src[src_y as usize * canvas_w + src_x as usize];
                        if mask > 0 {
                            let a = mul_u8(mask, style.shadow_rgba[3]);
                            acc = over_straight(
                                [
                                    style.shadow_rgba[0],
                                    style.shadow_rgba[1],
                                    style.shadow_rgba[2],
                                    a,
                                ],
                                acc,
                            );
                        }
                    }
                }

                // 2. Outline (middle layer)
                if let Some(ref oa) = outline_alpha {
                    if style.outline_rgba[3] > 0 {
                        let mask = oa[idx];
                        if mask > 0 {
                            let a = mul_u8(mask, style.outline_rgba[3]);
                            acc = over_straight(
                                [
                                    style.outline_rgba[0],
                                    style.outline_rgba[1],
                                    style.outline_rgba[2],
                                    a,
                                ],
                                acc,
                            );
                        }
                    }
                }

                // 3. Glyph fill (top layer)
                let gmask = glyph_alpha[idx];
                if gmask > 0 && style.text_rgba[3] > 0 {
                    let a = mul_u8(gmask, style.text_rgba[3]);
                    acc = over_straight(
                        [
                            style.text_rgba[0],
                            style.text_rgba[1],
                            style.text_rgba[2],
                            a,
                        ],
                        acc,
                    );
                }

                let out = idx * 4;
                rgba[out..out + 4].copy_from_slice(&acc);
            }
        }

        // Tight-crop to non-zero alpha bounding box.
        tight_crop(
            canvas_min_x as u32,
            canvas_min_y as u32,
            canvas_w,
            canvas_h,
            &rgba,
        )
    }

    fn wrap_text(&self, text: &str, px: f32, max_width: f32) -> Vec<String> {
        let space_w = self.font.metrics(' ', px).advance_width;
        let mut out_lines = Vec::new();

        for paragraph in text.split('\n') {
            if paragraph.trim().is_empty() {
                out_lines.push(String::new());
                continue;
            }

            let mut current = String::new();
            let mut current_w: f32 = 0.0;

            for word in paragraph.split_whitespace() {
                let word_w = self.measure_str(word, px);

                if current.is_empty() {
                    if word_w <= max_width {
                        current.push_str(word);
                        current_w = word_w;
                    } else {
                        self.push_broken_word(word, px, max_width, &mut out_lines, &mut current);
                        current_w = self.measure_str(&current, px);
                    }
                } else if current_w + space_w + word_w <= max_width {
                    current.push(' ');
                    current.push_str(word);
                    current_w += space_w + word_w;
                } else {
                    out_lines.push(std::mem::take(&mut current));
                    if word_w <= max_width {
                        current.push_str(word);
                        current_w = word_w;
                    } else {
                        self.push_broken_word(word, px, max_width, &mut out_lines, &mut current);
                        current_w = self.measure_str(&current, px);
                    }
                }
            }

            if !current.is_empty() {
                out_lines.push(current);
            }
        }

        out_lines
    }

    fn push_broken_word(
        &self,
        word: &str,
        px: f32,
        max_width: f32,
        out_lines: &mut Vec<String>,
        current: &mut String,
    ) {
        let mut line_w: f32 = 0.0;
        let mut prev: Option<char> = None;

        for ch in word.chars() {
            let kern = prev
                .and_then(|p| self.font.horizontal_kern(p, ch, px))
                .unwrap_or(0.0);
            let adv = self.font.metrics(ch, px).advance_width;

            if !current.is_empty() && line_w + kern + adv > max_width {
                out_lines.push(std::mem::take(current));
                current.push(ch);
                line_w = adv;
                prev = Some(ch);
            } else {
                current.push(ch);
                line_w += kern + adv;
                prev = Some(ch);
            }
        }
    }

    fn measure_str(&self, s: &str, px: f32) -> f32 {
        let mut width: f32 = 0.0;
        let mut prev: Option<char> = None;
        for ch in s.chars() {
            if let Some(p) = prev {
                if let Some(k) = self.font.horizontal_kern(p, ch, px) {
                    width += k;
                }
            }
            width += self.font.metrics(ch, px).advance_width;
            prev = Some(ch);
        }
        width
    }
}

fn try_alloc_zeroed(len: usize) -> Result<Vec<u8>, SubrenderError> {
    let mut v = Vec::new();
    v.try_reserve_exact(len)
        .map_err(|_| SubrenderError::AllocationFailed { bytes: len })?;
    v.resize(len, 0);
    Ok(v)
}

fn dilate_disk(
    src: &[u8],
    width: usize,
    height: usize,
    radius: i32,
) -> Result<Vec<u8>, SubrenderError> {
    let mut dst = try_alloc_zeroed(src.len())?;
    let mut offsets = Vec::new();
    let r2 = radius * radius;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx * dx + dy * dy <= r2 {
                offsets.push((dx, dy));
            }
        }
    }

    let w_i32 = width as i32;
    let h_i32 = height as i32;

    for y in 0..height {
        let y_i32 = y as i32;
        for x in 0..width {
            let x_i32 = x as i32;
            let mut max_a = 0u8;
            for &(dx, dy) in &offsets {
                let nx = x_i32 + dx;
                let ny = y_i32 + dy;
                if nx >= 0 && nx < w_i32 && ny >= 0 && ny < h_i32 {
                    let a = src[ny as usize * width + nx as usize];
                    if a > max_a {
                        max_a = a;
                        if max_a == 255 {
                            break;
                        }
                    }
                }
            }
            dst[y * width + x] = max_a;
        }
    }

    Ok(dst)
}

#[inline]
fn mul_u8(a: u8, b: u8) -> u8 {
    ((u16::from(a) * u16::from(b) + 127) / 255) as u8
}

/// Pure-integer straight-alpha Porter-Duff `source-over` compositing.
#[inline]
fn over_straight(src: [u8; 4], dst: [u8; 4]) -> [u8; 4] {
    let sa = u32::from(src[3]);
    if sa == 0 {
        return dst;
    }
    let da = u32::from(dst[3]);
    if sa == 255 || da == 0 {
        return src;
    }

    let inv_sa = 255 - sa;
    // out_a = sa + da * (255 - sa) / 255  (scaled by 255: out_a_255 = sa*255 + da*inv_sa)
    let out_a_255 = sa * 255 + da * inv_sa;
    let out_a = (out_a_255 + 127) / 255;
    if out_a == 0 {
        return [0, 0, 0, 0];
    }

    let blend_ch = |sc: u8, dc: u8| -> u8 {
        let num = u32::from(sc) * sa * 255 + u32::from(dc) * da * inv_sa;
        ((num + out_a_255 / 2) / out_a_255).min(255) as u8
    };

    [
        blend_ch(src[0], dst[0]),
        blend_ch(src[1], dst[1]),
        blend_ch(src[2], dst[2]),
        out_a.min(255) as u8,
    ]
}

fn tight_crop(
    origin_x: u32,
    origin_y: u32,
    width: usize,
    height: usize,
    rgba: &[u8],
) -> Result<RenderedOverlay, SubrenderError> {
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0usize;
    let mut max_y = 0usize;

    for y in 0..height {
        for x in 0..width {
            if rgba[(y * width + x) * 4 + 3] > 0 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    if min_x > max_x || min_y > max_y {
        return Ok(RenderedOverlay::empty());
    }

    let crop_w = max_x - min_x + 1;
    let crop_h = max_y - min_y + 1;
    let bytes = crop_w
        .checked_mul(crop_h)
        .and_then(|px| px.checked_mul(4))
        .ok_or(SubrenderError::AllocationFailed { bytes: usize::MAX })?;
    let mut cropped = try_alloc_zeroed(bytes)?;

    for row in 0..crop_h {
        let src_start = ((min_y + row) * width + min_x) * 4;
        let dst_start = row * crop_w * 4;
        cropped[dst_start..dst_start + crop_w * 4]
            .copy_from_slice(&rgba[src_start..src_start + crop_w * 4]);
    }

    Ok(RenderedOverlay {
        x: origin_x + min_x as u32,
        y: origin_y + min_y as u32,
        width: crop_w as u32,
        height: crop_h as u32,
        rgba: cropped,
    })
}

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use crate::error::SubrenderError;
use crate::raster::{over_straight, try_alloc_zeroed, RenderedOverlay};

/// Default maximum pixel area for an intermediate full-resolution RGBA composite buffer
/// when multiple overlapping overlays are blended together via [`blend_overlays_yuv420`].
pub const DEFAULT_MAX_COMPOSITE_PIXELS: usize = 4_194_304;

/// Color matrix and range used for deterministic integer RGB-to-YUV conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorMatrix {
    /// ITU-R BT.601 studio/limited range (`Y: 16..=235`, `Cb/Cr: 16..=240`).
    #[default]
    Bt601Limited,
    /// ITU-R BT.601 full/PC range (`Y/Cb/Cr: 0..=255`).
    Bt601Full,
    /// ITU-R BT.709 studio/limited range (`Y: 16..=235`, `Cb/Cr: 16..=240`).
    Bt709Limited,
    /// ITU-R BT.709 full/PC range (`Y/Cb/Cr: 0..=255`).
    Bt709Full,
}

/// Inclusive pixel and 16-pixel macroblock row bounds covered by non-zero overlay alpha.
///
/// Note: bounds describe the tight bounding box of all visible pixels where overlay alpha
/// was `> 0`, even when blending happens to leave an individual destination byte numerically
/// unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DirtyRegion {
    /// Inclusive minimum modified X pixel coordinate.
    pub min_x: u32,
    /// Inclusive minimum modified Y pixel coordinate.
    pub min_y: u32,
    /// Inclusive maximum modified X pixel coordinate.
    pub max_x: u32,
    /// Inclusive maximum modified Y pixel coordinate.
    pub max_y: u32,
    /// Inclusive first 16-pixel macroblock row touched (`min_y / 16`).
    pub min_mb_row: usize,
    /// Inclusive last 16-pixel macroblock row touched (`max_y / 16`).
    pub max_mb_row: usize,
}

impl DirtyRegion {
    /// Returns the inclusive range of 16-pixel macroblock rows touched.
    #[must_use]
    pub const fn mb_row_range(&self) -> RangeInclusive<usize> {
        self.min_mb_row..=self.max_mb_row
    }

    /// Merges two [`DirtyRegion`]s into their tight union.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        let min_x = self.min_x.min(other.min_x);
        let min_y = self.min_y.min(other.min_y);
        let max_x = self.max_x.max(other.max_x);
        let max_y = self.max_y.max(other.max_y);
        Self {
            min_x,
            min_y,
            max_x,
            max_y,
            min_mb_row: (min_y as usize) / 16,
            max_mb_row: (max_y as usize) / 16,
        }
    }
}

/// Mutable planar YUV420p frame view with explicit luma and chroma strides.
pub struct Yuv420PlanesMut<'a> {
    /// Frame width in pixels (must be non-zero, even, and `<= u32::MAX`).
    pub width: usize,
    /// Frame height in pixels (must be non-zero, even, and `<= u32::MAX`).
    pub height: usize,
    /// Stride in bytes between consecutive rows in `y` (`>= width`).
    pub y_stride: usize,
    /// Stride in bytes between consecutive rows in `cb` and `cr` (`>= width / 2`).
    pub uv_stride: usize,
    /// Luma (`Y`) plane buffer.
    pub y: &'a mut [u8],
    /// Chroma-blue (`Cb`/`U`) plane buffer (subsampled 2x2).
    pub cb: &'a mut [u8],
    /// Chroma-red (`Cr`/`V`) plane buffer (subsampled 2x2).
    pub cr: &'a mut [u8],
}

impl<'a> Yuv420PlanesMut<'a> {
    /// Constructs and validates a mutable YUV420p plane view.
    pub fn new(
        width: usize,
        height: usize,
        y_stride: usize,
        uv_stride: usize,
        y: &'a mut [u8],
        cb: &'a mut [u8],
        cr: &'a mut [u8],
    ) -> Result<Self, SubrenderError> {
        let planes = Self {
            width,
            height,
            y_stride,
            uv_stride,
            y,
            cb,
            cr,
        };
        planes.validate()?;
        Ok(planes)
    }

    /// Validates dimensions, strides, and plane slice lengths using checked arithmetic.
    pub fn validate(&self) -> Result<(), SubrenderError> {
        if self.width == 0 || self.height == 0 {
            return Err(SubrenderError::InvalidYuvPlanes(
                "width and height must be non-zero".to_string(),
            ));
        }
        if self.width > u32::MAX as usize || self.height > u32::MAX as usize {
            return Err(SubrenderError::InvalidYuvPlanes(format!(
                "YUV420p dimensions ({}x{}) exceed u32::MAX",
                self.width, self.height
            )));
        }
        if self.width % 2 != 0 || self.height % 2 != 0 {
            return Err(SubrenderError::InvalidYuvPlanes(format!(
                "YUV420p dimensions ({}x{}) must be even",
                self.width, self.height
            )));
        }

        let chroma_w = self.width / 2;
        let chroma_h = self.height / 2;

        if self.y_stride < self.width {
            return Err(SubrenderError::InvalidYuvPlanes(format!(
                "y_stride ({}) < width ({})",
                self.y_stride, self.width
            )));
        }
        if self.uv_stride < chroma_w {
            return Err(SubrenderError::InvalidYuvPlanes(format!(
                "uv_stride ({}) < width/2 ({chroma_w})",
                self.uv_stride
            )));
        }

        let required_y = (self.height - 1)
            .checked_mul(self.y_stride)
            .and_then(|v| v.checked_add(self.width))
            .ok_or_else(|| {
                SubrenderError::InvalidYuvPlanes("luma plane size overflow".to_string())
            })?;
        if self.y.len() < required_y {
            return Err(SubrenderError::InvalidYuvPlanes(format!(
                "y plane too small: {} < {required_y}",
                self.y.len()
            )));
        }

        let required_uv = (chroma_h - 1)
            .checked_mul(self.uv_stride)
            .and_then(|v| v.checked_add(chroma_w))
            .ok_or_else(|| {
                SubrenderError::InvalidYuvPlanes("chroma plane size overflow".to_string())
            })?;
        if self.cb.len() < required_uv {
            return Err(SubrenderError::InvalidYuvPlanes(format!(
                "cb plane too small: {} < {required_uv}",
                self.cb.len()
            )));
        }
        if self.cr.len() < required_uv {
            return Err(SubrenderError::InvalidYuvPlanes(format!(
                "cr plane too small: {} < {required_uv}",
                self.cr.len()
            )));
        }

        Ok(())
    }
}

/// Converts an 8-bit RGB triple into 8-bit `(Y, Cb, Cr)` using deterministic 8-bit
/// fixed-point integer arithmetic (scaled by 256, rounded to nearest).
///
/// # Numerical Tolerance
///
/// Coefficients are 8-bit fixed-point approximations of the ITU-R BT.601 and BT.709
/// matrices chosen so that neutral grays `(v, v, v)` map to exact `(Cb, Cr) = (128, 128)`
/// and black/white endpoints match exact studio/full limits. Individual saturated channels
/// are within `±1` LSB of the double-precision ITU-R equations.
#[must_use]
pub const fn rgb_to_yuv(r: u8, g: u8, b: u8, matrix: ColorMatrix) -> (u8, u8, u8) {
    let r = r as i32;
    let g = g as i32;
    let b = b as i32;

    match matrix {
        ColorMatrix::Bt601Limited => {
            let y = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
            let cb = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
            let cr = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
            (
                clamp_i32(y, 16, 235),
                clamp_i32(cb, 16, 240),
                clamp_i32(cr, 16, 240),
            )
        }
        ColorMatrix::Bt601Full => {
            let y = (77 * r + 150 * g + 29 * b + 128) >> 8;
            let cb = ((-43 * r - 85 * g + 128 * b + 128) >> 8) + 128;
            let cr = ((128 * r - 107 * g - 21 * b + 128) >> 8) + 128;
            (
                clamp_i32(y, 0, 255),
                clamp_i32(cb, 0, 255),
                clamp_i32(cr, 0, 255),
            )
        }
        ColorMatrix::Bt709Limited => {
            let y = ((47 * r + 157 * g + 16 * b + 128) >> 8) + 16;
            let cb = ((-26 * r - 86 * g + 112 * b + 128) >> 8) + 128;
            let cr = ((112 * r - 102 * g - 10 * b + 128) >> 8) + 128;
            (
                clamp_i32(y, 16, 235),
                clamp_i32(cb, 16, 240),
                clamp_i32(cr, 16, 240),
            )
        }
        ColorMatrix::Bt709Full => {
            let y = (54 * r + 183 * g + 19 * b + 128) >> 8;
            let cb = ((-29 * r - 99 * g + 128 * b + 128) >> 8) + 128;
            let cr = ((128 * r - 116 * g - 12 * b + 128) >> 8) + 128;
            (
                clamp_i32(y, 0, 255),
                clamp_i32(cb, 0, 255),
                clamp_i32(cr, 0, 255),
            )
        }
    }
}

#[inline]
const fn clamp_i32(v: i32, lo: i32, hi: i32) -> u8 {
    if v < lo {
        lo as u8
    } else if v > hi {
        hi as u8
    } else {
        v as u8
    }
}

#[inline]
const fn blend_u8(src: u8, dst: u8, alpha: u8) -> u8 {
    let a = alpha as u32;
    ((src as u32 * a + dst as u32 * (255 - a) + 127) / 255) as u8
}

/// Deterministically blends a single straight-RGBA [`RenderedOverlay`] onto planar
/// YUV420p buffers using pure integer arithmetic.
///
/// - Luma (`Y`) is alpha-blended per pixel: `(src * a + dst * (255 - a) + 127) / 255`.
/// - Chroma (`Cb`, `Cr`) uses single-rounding 2x2 box-filtered blending:
///   `(sum(ch * a) + dst * (1020 - sum_a) + 510) / 1020`.
/// - Returns `Ok(None)` if the overlay is empty, completely outside the frame,
///   or has zero alpha on every visible pixel.
/// - Returns `Ok(Some(DirtyRegion))` reporting the exact non-zero alpha pixel bounding box
///   and inclusive 16-pixel macroblock row range (`min_mb_row..=max_mb_row`) touched.
pub fn blend_overlay_yuv420(
    planes: &mut Yuv420PlanesMut<'_>,
    overlay: &RenderedOverlay,
    matrix: ColorMatrix,
) -> Result<Option<DirtyRegion>, SubrenderError> {
    planes.validate()?;
    overlay.validate()?;

    if overlay.is_empty() {
        return Ok(None);
    }

    let ox = overlay.x as usize;
    let oy = overlay.y as usize;
    if ox >= planes.width || oy >= planes.height {
        return Ok(None);
    }

    let ow = overlay.width as usize;
    let oh = overlay.height as usize;

    let clip_w = ow.min(planes.width - ox);
    let clip_h = oh.min(planes.height - oy);
    if clip_w == 0 || clip_h == 0 {
        return Ok(None);
    }

    // Pass 1: Blend luma (Y) per pixel and record exact modified bounds.
    let mut min_x = usize::MAX;
    let mut min_y = usize::MAX;
    let mut max_x = 0usize;
    let mut max_y = 0usize;

    for dy in 0..clip_h {
        let fy = oy + dy;
        let y_row = fy * planes.y_stride;
        let o_row = dy * ow * 4;
        for dx in 0..clip_w {
            let px_off = o_row + dx * 4;
            let a = overlay.rgba[px_off + 3];
            if a == 0 {
                continue;
            }
            let r = overlay.rgba[px_off];
            let g = overlay.rgba[px_off + 1];
            let b = overlay.rgba[px_off + 2];
            let (src_y, _, _) = rgb_to_yuv(r, g, b, matrix);

            let fx = ox + dx;
            let dst = &mut planes.y[y_row + fx];
            *dst = blend_u8(src_y, *dst, a);

            min_x = min_x.min(fx);
            min_y = min_y.min(fy);
            max_x = max_x.max(fx);
            max_y = max_y.max(fy);
        }
    }

    if min_x > max_x || min_y > max_y {
        return Ok(None);
    }

    // Pass 2: Blend 2x2 subsampled chroma (Cb, Cr) with single final rounding.
    let cx_start = min_x / 2;
    let cx_end = max_x / 2;
    let cy_start = min_y / 2;
    let cy_end = max_y / 2;

    let ox_end = ox + clip_w;
    let oy_end = oy + clip_h;

    for cy in cy_start..=cy_end {
        let uv_row = cy * planes.uv_stride;
        let base_y = cy * 2;
        for cx in cx_start..=cx_end {
            let base_x = cx * 2;
            let mut sum_a: u32 = 0;
            let mut sum_cb_a: u32 = 0;
            let mut sum_cr_a: u32 = 0;

            for sub_y in 0..2usize {
                let fy = base_y + sub_y;
                if fy < oy || fy >= oy_end {
                    continue;
                }
                let o_row = (fy - oy) * ow * 4;
                for sub_x in 0..2usize {
                    let fx = base_x + sub_x;
                    if fx < ox || fx >= ox_end {
                        continue;
                    }
                    let px_off = o_row + (fx - ox) * 4;
                    let a = u32::from(overlay.rgba[px_off + 3]);
                    if a == 0 {
                        continue;
                    }
                    let (_, cb, cr) = rgb_to_yuv(
                        overlay.rgba[px_off],
                        overlay.rgba[px_off + 1],
                        overlay.rgba[px_off + 2],
                        matrix,
                    );
                    sum_a += a;
                    sum_cb_a += u32::from(cb) * a;
                    sum_cr_a += u32::from(cr) * a;
                }
            }

            if sum_a == 0 {
                continue;
            }

            let inv_sum_a = 1020 - sum_a;
            let uv_idx = uv_row + cx;
            let dst_cb = u32::from(planes.cb[uv_idx]);
            let dst_cr = u32::from(planes.cr[uv_idx]);
            planes.cb[uv_idx] = ((sum_cb_a + dst_cb * inv_sum_a + 510) / 1020).min(255) as u8;
            planes.cr[uv_idx] = ((sum_cr_a + dst_cr * inv_sum_a + 510) / 1020).min(255) as u8;
        }
    }

    Ok(Some(DirtyRegion {
        min_x: min_x as u32,
        min_y: min_y as u32,
        max_x: max_x as u32,
        max_y: max_y as u32,
        min_mb_row: min_y / 16,
        max_mb_row: max_y / 16,
    }))
}

/// Deterministically blends multiple straight-RGBA [`RenderedOverlay`]s onto planar
/// YUV420p buffers in input order (painter's algorithm: later overlays paint over
/// earlier ones).
///
/// All planes and overlays are validated before any destination pixel is modified.
/// Overlap detection across `m` visible overlays runs a horizontal sweep-line on 2x2
/// chroma-block bounding boxes (`O(m log m)` for disjoint overlays, `O(m^2)` worst case
/// when many boxes overlap on X). When two or more overlays share any 2x2 chroma block,
/// they are composited at full RGBA resolution into a bounded union buffer
/// (capped at [`DEFAULT_MAX_COMPOSITE_PIXELS`]) before chroma downsampling so overlapping
/// overlays never double-saturate shared chroma samples.
pub fn blend_overlays_yuv420(
    planes: &mut Yuv420PlanesMut<'_>,
    overlays: &[&RenderedOverlay],
    matrix: ColorMatrix,
) -> Result<Option<DirtyRegion>, SubrenderError> {
    blend_overlays_yuv420_with_limit(planes, overlays, matrix, DEFAULT_MAX_COMPOSITE_PIXELS)
}

pub(crate) fn blend_overlays_yuv420_with_limit(
    planes: &mut Yuv420PlanesMut<'_>,
    overlays: &[&RenderedOverlay],
    matrix: ColorMatrix,
    max_composite_pixels: usize,
) -> Result<Option<DirtyRegion>, SubrenderError> {
    planes.validate()?;
    for ov in overlays {
        ov.validate()?;
    }

    // Collect overlays that intersect the frame.
    let mut visible: Vec<(&RenderedOverlay, usize, usize, usize, usize)> = Vec::new();
    for &ov in overlays {
        if ov.is_empty() {
            continue;
        }
        let ox = ov.x as usize;
        let oy = ov.y as usize;
        if ox >= planes.width || oy >= planes.height {
            continue;
        }
        let clip_w = (ov.width as usize).min(planes.width - ox);
        let clip_h = (ov.height as usize).min(planes.height - oy);
        if clip_w == 0 || clip_h == 0 {
            continue;
        }
        visible.push((ov, ox, oy, ox + clip_w, oy + clip_h));
    }

    if visible.is_empty() {
        return Ok(None);
    }
    if visible.len() == 1 {
        return blend_overlay_yuv420(planes, visible[0].0, matrix);
    }

    // Sweep-line check on 2x2 chroma-block rects sorted by cx0 (O(m log m) when disjoint).
    let mut chroma_rects: Vec<(usize, usize, usize, usize)> = visible
        .iter()
        .map(|&(_, x0, y0, x1, y1)| (x0 / 2, (x1 - 1) / 2, y0 / 2, (y1 - 1) / 2))
        .collect();
    chroma_rects.sort_unstable_by_key(|&(cx0, _, cy0, _)| (cx0, cy0));

    let mut any_chroma_overlap = false;
    'outer: for i in 0..chroma_rects.len() {
        let (_, acx1, acy0, acy1) = chroma_rects[i];
        for &(bcx0, _, bcy0, bcy1) in &chroma_rects[i + 1..] {
            if bcx0 > acx1 {
                break;
            }
            if acy0 <= bcy1 && bcy0 <= acy1 {
                any_chroma_overlap = true;
                break 'outer;
            }
        }
    }

    if !any_chroma_overlap {
        let mut merged: Option<DirtyRegion> = None;
        for (ov, _, _, _, _) in visible {
            if let Some(dirty) = blend_overlay_yuv420(planes, ov, matrix)? {
                merged = Some(match merged {
                    Some(prev) => prev.union(dirty),
                    None => dirty,
                });
            }
        }
        return Ok(merged);
    }

    // Composite all visible overlays at full RGBA resolution into a bounded union buffer.
    let mut ux0 = usize::MAX;
    let mut uy0 = usize::MAX;
    let mut ux1 = 0usize;
    let mut uy1 = 0usize;
    for &(_, x0, y0, x1, y1) in &visible {
        ux0 = ux0.min(x0);
        uy0 = uy0.min(y0);
        ux1 = ux1.max(x1);
        uy1 = uy1.max(y1);
    }

    let comp_w = ux1 - ux0;
    let comp_h = uy1 - uy0;
    let comp_pixels = comp_w
        .checked_mul(comp_h)
        .ok_or(SubrenderError::ResourceLimitExceeded {
            what: "composite_overlay_pixels",
            actual: usize::MAX,
            limit: max_composite_pixels,
        })?;
    if comp_pixels > max_composite_pixels {
        return Err(SubrenderError::ResourceLimitExceeded {
            what: "composite_overlay_pixels",
            actual: comp_pixels,
            limit: max_composite_pixels,
        });
    }
    let comp_bytes = comp_pixels
        .checked_mul(4)
        .ok_or(SubrenderError::AllocationFailed { bytes: usize::MAX })?;
    let mut rgba = try_alloc_zeroed(comp_bytes)?;

    for (ov, ox, oy, ox_end, oy_end) in visible {
        let ow = ov.width as usize;
        for fy in oy..oy_end {
            let src_row = (fy - oy) * ow * 4;
            let dst_row = (fy - uy0) * comp_w * 4;
            for fx in ox..ox_end {
                let s_off = src_row + (fx - ox) * 4;
                let sa = ov.rgba[s_off + 3];
                if sa == 0 {
                    continue;
                }
                let src_px = [ov.rgba[s_off], ov.rgba[s_off + 1], ov.rgba[s_off + 2], sa];
                let d_off = dst_row + (fx - ux0) * 4;
                let dst_px = [
                    rgba[d_off],
                    rgba[d_off + 1],
                    rgba[d_off + 2],
                    rgba[d_off + 3],
                ];
                let out_px = over_straight(src_px, dst_px);
                rgba[d_off..d_off + 4].copy_from_slice(&out_px);
            }
        }
    }

    let composited = RenderedOverlay {
        x: ux0 as u32,
        y: uy0 as u32,
        width: comp_w as u32,
        height: comp_h as u32,
        rgba,
    };
    blend_overlay_yuv420(planes, &composited, matrix)
}

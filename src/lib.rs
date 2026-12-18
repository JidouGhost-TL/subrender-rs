//! Pure-Rust subtitle parser, software font rasterizer, and deterministic integer
//! YUV420p compositor.
//!
//! `subrender` is designed for deterministic, dependency-light subtitle burn-in across
//! native and WebAssembly (`wasm32-unknown-unknown`) targets with `#![forbid(unsafe_code)]`.
//!
//! # Architecture
//!
//! - **Subtitle parsing**: [`parse_srt`] (SubRip `.srt`) and [`parse_ass`] (restricted
//!   ASS/SSA `[Events]`) produce validated [`Cue`] lists with exact integer frame timing.
//! - **Versioned `.subrecipe` JSON**: [`SubtitleRecipe`] (`"subrender.recipe/1"`) bundles
//!   frame geometry, color matrix, [`SubtitleStyle`], and cues with strict validation.
//! - **Software font rasterization**: [`FontRenderer`] wraps `fontdue` to word-wrap,
//!   rasterize, outline, drop-shadow, and tight-crop cues into [`RenderedOverlay`]s under
//!   explicit [`RenderLimits`].
//! - **Deterministic YUV420p compositing**: [`blend_overlay_yuv420`] performs pure integer
//!   BT.601 / BT.709 RGB-to-YUV conversion and alpha blending, returning a [`DirtyRegion`]
//!   with the exact 16-pixel macroblock row range (`min_mb_row..=max_mb_row`) touched.
//! - **Cached frame burning**: [`SubtitleBurner`] caches rendered overlays per unique cue
//!   text so multi-thousand-frame burns rasterize each distinct cue only once.
//!
//! # Quick Example
//!
//! ```
//! use subrender::{
//!     blend_overlay_yuv420, parse_srt, ColorMatrix, RenderedOverlay, Yuv420PlanesMut,
//! };
//!
//! let cues = parse_srt("1\n00:00:01,000 --> 00:00:03,000\n{\\an8}Hello, world!\n").unwrap();
//! assert_eq!(cues.len(), 1);
//! assert!(cues[0].active_at_frame(60, 30, 1).unwrap());
//!
//! // Blend a 4x4 opaque white overlay onto a 32x32 YUV420p frame.
//! let mut y = vec![16u8; 32 * 32];
//! let mut cb = vec![128u8; 16 * 16];
//! let mut cr = vec![128u8; 16 * 16];
//! let mut planes = Yuv420PlanesMut::new(32, 32, 32, 16, &mut y, &mut cb, &mut cr).unwrap();
//! let overlay = RenderedOverlay {
//!     x: 4,
//!     y: 16,
//!     width: 4,
//!     height: 4,
//!     rgba: vec![255u8; 4 * 4 * 4],
//! };
//! let dirty = blend_overlay_yuv420(&mut planes, &overlay, ColorMatrix::Bt601Limited)
//!     .unwrap()
//!     .unwrap();
//! assert_eq!(dirty.min_mb_row, 1);
//! assert_eq!(dirty.max_mb_row, 1);
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::collections::HashMap;

/// Restricted ASS/SSA (`[Events]`) subtitle parser.
pub mod ass;
/// Subtitle cue model, alignment, and exact integer frame timing.
pub mod cue;
/// Error types returned by `subrender`.
pub mod error;
/// Pure-Rust software font rasterizer and overlay styling.
pub mod raster;
/// Versioned `.subrecipe` JSON schema.
pub mod recipe;
/// SubRip (`.srt`) subtitle parser.
pub mod srt;
/// Deterministic integer YUV420p compositor and dirty-region tracking.
pub mod yuv;

pub use ass::parse_ass;
pub use cue::{frame_timestamp_ms, Alignment, Cue, HorizontalAlign, VerticalAlign};
pub use error::SubrenderError;
pub use raster::{
    FontRenderer, RenderLimits, RenderedOverlay, SubtitleStyle, MAX_FONT_SIZE_PX, MAX_OUTLINE_PX,
    MAX_SHADOW_OFFSET_PX,
};
pub use recipe::{SubtitleRecipe, RECIPE_SCHEMA};
pub use srt::parse_srt;
pub use yuv::{blend_overlay_yuv420, rgb_to_yuv, ColorMatrix, DirtyRegion, Yuv420PlanesMut};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    text: String,
    alignment: Alignment,
    frame_width: u32,
    frame_height: u32,
}

/// High-level subtitle burn-in driver that caches rendered overlays per unique cue text.
///
/// Rendering thousands of video frames across a handful of cues only rasterizes each
/// distinct `(text, alignment, frame_width, frame_height)` tuple once.
#[derive(Debug)]
pub struct SubtitleBurner {
    renderer: FontRenderer,
    cues: Vec<Cue>,
    style: SubtitleStyle,
    color_matrix: ColorMatrix,
    cache: HashMap<CacheKey, RenderedOverlay>,
}

impl SubtitleBurner {
    /// Creates a new [`SubtitleBurner`] after validating the style and all cues.
    pub fn new(
        renderer: FontRenderer,
        cues: Vec<Cue>,
        style: SubtitleStyle,
        color_matrix: ColorMatrix,
    ) -> Result<Self, SubrenderError> {
        style.validate()?;
        for cue in &cues {
            cue.validate()?;
        }
        Ok(Self {
            renderer,
            cues,
            style,
            color_matrix,
            cache: HashMap::new(),
        })
    }

    /// Creates a [`SubtitleBurner`] from a validated [`SubtitleRecipe`].
    pub fn from_recipe(
        renderer: FontRenderer,
        recipe: SubtitleRecipe,
    ) -> Result<Self, SubrenderError> {
        recipe.validate()?;
        Self::new(renderer, recipe.cues, recipe.style, recipe.color_matrix)
    }

    /// Returns the number of cached rendered overlays currently held.
    #[must_use]
    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    /// Clears all cached rendered overlays.
    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    /// Returns a slice of all cues loaded in this burner.
    #[must_use]
    pub fn cues(&self) -> &[Cue] {
        &self.cues
    }

    /// Returns the active [`SubtitleStyle`].
    #[must_use]
    pub fn style(&self) -> &SubtitleStyle {
        &self.style
    }

    /// Returns the active [`ColorMatrix`].
    #[must_use]
    pub const fn color_matrix(&self) -> ColorMatrix {
        self.color_matrix
    }

    /// Returns all cues active at `frame_index` for `fps_num / fps_den` FPS.
    pub fn active_cues_at_frame(
        &self,
        frame_index: usize,
        fps_num: u32,
        fps_den: u32,
    ) -> Result<Vec<&Cue>, SubrenderError> {
        if fps_num == 0 || fps_den == 0 {
            return Err(SubrenderError::InvalidFrameRate { fps_num, fps_den });
        }
        let mut active = Vec::new();
        for cue in &self.cues {
            if cue.active_at_frame(frame_index, fps_num, fps_den)? {
                active.push(cue);
            }
        }
        Ok(active)
    }

    /// Burns all cues active at `frame_index` (`fps_num / fps_den` FPS) directly onto
    /// `planes` using the cached overlay rasterizer and deterministic integer YUV420p
    /// compositor.
    ///
    /// Returns `Ok(None)` when no cue is active (or all active cues are blank), or
    /// `Ok(Some(DirtyRegion))` covering the union of all modified pixels and macroblock rows.
    pub fn burn_frame_yuv420(
        &mut self,
        frame_index: usize,
        fps_num: u32,
        fps_den: u32,
        planes: &mut Yuv420PlanesMut<'_>,
    ) -> Result<Option<DirtyRegion>, SubrenderError> {
        if fps_num == 0 || fps_den == 0 {
            return Err(SubrenderError::InvalidFrameRate { fps_num, fps_den });
        }
        planes.validate()?;

        let mut active_indices = Vec::new();
        for (i, cue) in self.cues.iter().enumerate() {
            if cue.active_at_frame(frame_index, fps_num, fps_den)? {
                active_indices.push(i);
            }
        }
        self.burn_cue_indices(&active_indices, planes)
    }

    /// Burns all cues active at timestamp `t_ms` onto `planes`.
    pub fn burn_ms_yuv420(
        &mut self,
        t_ms: u64,
        planes: &mut Yuv420PlanesMut<'_>,
    ) -> Result<Option<DirtyRegion>, SubrenderError> {
        planes.validate()?;

        let mut active_indices = Vec::new();
        for (i, cue) in self.cues.iter().enumerate() {
            if cue.active_at_ms(t_ms) {
                active_indices.push(i);
            }
        }
        self.burn_cue_indices(&active_indices, planes)
    }

    fn burn_cue_indices(
        &mut self,
        indices: &[usize],
        planes: &mut Yuv420PlanesMut<'_>,
    ) -> Result<Option<DirtyRegion>, SubrenderError> {
        if indices.is_empty() {
            return Ok(None);
        }

        let frame_width = u32::try_from(planes.width).map_err(|_| {
            SubrenderError::InvalidYuvPlanes("plane width exceeds u32::MAX".to_string())
        })?;
        let frame_height = u32::try_from(planes.height).map_err(|_| {
            SubrenderError::InvalidYuvPlanes("plane height exceeds u32::MAX".to_string())
        })?;

        let mut merged_dirty: Option<DirtyRegion> = None;

        for &idx in indices {
            let alignment = self.cues[idx].align.unwrap_or(self.style.alignment);
            let key = CacheKey {
                text: self.cues[idx].text.clone(),
                alignment,
                frame_width,
                frame_height,
            };

            if !self.cache.contains_key(&key) {
                let mut effective_style = self.style.clone();
                effective_style.alignment = alignment;
                let overlay = self.renderer.render_cue(
                    &key.text,
                    frame_width,
                    frame_height,
                    &effective_style,
                )?;
                self.cache.insert(key.clone(), overlay);
            }

            let overlay = &self.cache[&key];
            if let Some(dirty) = blend_overlay_yuv420(planes, overlay, self.color_matrix)? {
                merged_dirty = Some(match merged_dirty {
                    Some(prev) => prev.union(dirty),
                    None => dirty,
                });
            }
        }

        Ok(merged_dirty)
    }
}

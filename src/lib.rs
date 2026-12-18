//! Pure-Rust subtitle parser, software font rasterizer, and deterministic integer
//! YUV420p compositor.
//!
//! `subrender` is designed for deterministic, dependency-light subtitle burn-in across
//! native and WebAssembly (`wasm32-unknown-unknown`) targets with `#![forbid(unsafe_code)]`.
//!
//! # Architecture
//!
//! - **Subtitle parsing**: [`parse_srt`] / [`parse_srt_with_limits`] (SubRip `.srt`) and
//!   [`parse_ass`] / [`parse_ass_with_limits`] (restricted ASS/SSA `[Events]`) produce
//!   validated [`Cue`] lists with exact integer frame timing under configurable [`ParseLimits`].
//! - **Versioned `.subrecipe` JSON**: [`SubtitleRecipe`] (`"subrender.recipe/1"`) bundles
//!   even YUV420p frame geometry, frame rate, color matrix, [`SubtitleStyle`], and cues with
//!   strict validation.
//! - **Software font rasterization**: [`FontRenderer`] wraps `fontdue` to word-wrap,
//!   rasterize, outline, drop-shadow, and tight-crop cues into [`RenderedOverlay`]s under
//!   explicit [`RenderLimits`].
//! - **Deterministic YUV420p compositing**: [`blend_overlay_yuv420`] and
//!   [`blend_overlays_yuv420`] perform pure integer BT.601 / BT.709 RGB-to-YUV conversion
//!   and single-rounding alpha blending, returning a [`DirtyRegion`] with the exact 16-pixel
//!   macroblock row range (`min_mb_row..=max_mb_row`) touched.
//! - **Bounded cached frame burning**: [`SubtitleBurner`] indexes cues for fast interval
//!   lookup, caches rendered overlays under a configurable byte-budgeted LRU policy, and
//!   prepares all active cues atomically before modifying destination planes.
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

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

/// Restricted ASS/SSA (`[Events]`) subtitle parser.
pub mod ass;
/// Subtitle cue model, alignment, parsing limits, and exact integer frame timing.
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

pub use ass::{parse_ass, parse_ass_with_limits};
pub use cue::{frame_timestamp_ms, Alignment, Cue, HorizontalAlign, ParseLimits, VerticalAlign};
pub use error::SubrenderError;
pub use raster::{
    FontRenderer, RenderLimits, RenderedOverlay, SubtitleStyle, MAX_FONT_SIZE_PX,
    MAX_LINE_SPACING_PX, MAX_MARGIN_PX, MAX_OUTLINE_PX, MAX_SHADOW_OFFSET_PX,
};
pub use recipe::{SubtitleRecipe, RECIPE_SCHEMA};
pub use srt::{parse_srt, parse_srt_with_limits};
pub use yuv::{
    blend_overlay_yuv420, blend_overlays_yuv420, rgb_to_yuv, ColorMatrix, DirtyRegion,
    Yuv420PlanesMut, DEFAULT_MAX_COMPOSITE_PIXELS,
};

use crate::yuv::blend_overlays_yuv420_with_limit;

/// Configuration for [`SubtitleBurner`] overlay caching and active-cue bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct BurnerConfig {
    /// Maximum total bytes retained by the overlay LRU cache (default: 16 MiB).
    /// Set to `0` to disable caching completely.
    pub max_cache_bytes: usize,
    /// Maximum byte size of any single overlay entry eligible for caching (default: 4 MiB).
    /// Larger overlays are still rendered on demand without evicting the entire cache.
    pub max_cache_entry_bytes: usize,
    /// Maximum aggregate RGBA byte size across all active overlays prepared for a single
    /// frame (default: 32 MiB). Enforced before modifying destination planes.
    pub max_frame_overlay_bytes: usize,
    /// Maximum number of simultaneously active cues permitted on a single frame (default: `64`).
    pub max_active_cues: usize,
}

impl Default for BurnerConfig {
    fn default() -> Self {
        Self {
            max_cache_bytes: 16 * 1024 * 1024,
            max_cache_entry_bytes: 4 * 1024 * 1024,
            max_frame_overlay_bytes: 32 * 1024 * 1024,
            max_active_cues: 64,
        }
    }
}

impl BurnerConfig {
    /// Creates a [`BurnerConfig`] with default cache and active-cue limits.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    text: String,
    alignment: Alignment,
    frame_width: u32,
    frame_height: u32,
}

/// Zero-allocation lookup trait allowing `&CacheKeyRef<'_>` lookups into `HashMap<CacheKey, _>`.
trait CacheKeyLookup {
    fn key_parts(&self) -> (&str, Alignment, u32, u32);
}

impl CacheKeyLookup for CacheKey {
    fn key_parts(&self) -> (&str, Alignment, u32, u32) {
        (
            self.text.as_str(),
            self.alignment,
            self.frame_width,
            self.frame_height,
        )
    }
}

struct CacheKeyRef<'a> {
    text: &'a str,
    alignment: Alignment,
    frame_width: u32,
    frame_height: u32,
}

impl CacheKeyLookup for CacheKeyRef<'_> {
    fn key_parts(&self) -> (&str, Alignment, u32, u32) {
        (
            self.text,
            self.alignment,
            self.frame_width,
            self.frame_height,
        )
    }
}

impl<'a> Borrow<dyn CacheKeyLookup + 'a> for CacheKey {
    fn borrow(&self) -> &(dyn CacheKeyLookup + 'a) {
        self
    }
}

impl PartialEq for dyn CacheKeyLookup + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.key_parts() == other.key_parts()
    }
}

impl Eq for dyn CacheKeyLookup + '_ {}

impl Hash for dyn CacheKeyLookup + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key_parts().hash(state);
    }
}

#[derive(Debug)]
struct CacheEntry {
    overlay: RenderedOverlay,
    bytes: usize,
    last_used: u64,
}

/// High-level subtitle burn-in driver with indexed cue lookup, a byte-budgeted LRU
/// overlay cache, and atomic multi-cue YUV420p compositing.
///
/// # Lookup Complexity
///
/// Active-cue lookup uses binary search on `start_ms` combined with prefix-maximum `end_ms`
/// pruning and sorts matched indices to preserve input order: `O(log N + k log k)` for
/// typical non-spanning subtitles, and `O(N)` worst-case when cues span the entire timeline.
///
/// # Cue Ordering & Collision Behavior
///
/// When multiple cues are active on the same frame, they are painted in their original
/// input order (later cues paint over earlier cues). If two or more active overlays share
/// any 2x2 chroma block, they are composited at full RGBA resolution before chroma
/// downsampling. All active overlays are prepared, budgeted against
/// [`BurnerConfig::max_frame_overlay_bytes`], and validated before any destination pixel is
/// modified so a failing cue never leaves partial writes.
#[derive(Debug)]
pub struct SubtitleBurner {
    renderer: FontRenderer,
    cues: Vec<Cue>,
    /// Indices into `cues` sorted by `(start_ms, original_index)`.
    sorted_order: Vec<usize>,
    /// `prefix_max_end_ms[i] = max_{j <= i} cues[sorted_order[j]].end_ms`.
    prefix_max_end_ms: Vec<u64>,
    style: SubtitleStyle,
    color_matrix: ColorMatrix,
    config: BurnerConfig,
    locked_geometry: Option<(u32, u32)>,
    locked_fps: Option<(u32, u32)>,
    cache: HashMap<CacheKey, CacheEntry>,
    cache_bytes: usize,
    access_tick: u64,
}

impl SubtitleBurner {
    /// Creates a new [`SubtitleBurner`] with default [`BurnerConfig`].
    pub fn new(
        renderer: FontRenderer,
        cues: Vec<Cue>,
        style: SubtitleStyle,
        color_matrix: ColorMatrix,
    ) -> Result<Self, SubrenderError> {
        Self::new_with_config(renderer, cues, style, color_matrix, BurnerConfig::default())
    }

    /// Creates a new [`SubtitleBurner`] with explicit [`BurnerConfig`].
    pub fn new_with_config(
        renderer: FontRenderer,
        cues: Vec<Cue>,
        style: SubtitleStyle,
        color_matrix: ColorMatrix,
        config: BurnerConfig,
    ) -> Result<Self, SubrenderError> {
        style.validate()?;
        for cue in &cues {
            cue.validate()?;
        }

        let mut sorted_order: Vec<usize> = (0..cues.len()).collect();
        sorted_order.sort_by_key(|&i| (cues[i].start_ms, i));

        let mut prefix_max_end_ms = Vec::with_capacity(cues.len());
        let mut running_max = 0u64;
        for &idx in &sorted_order {
            running_max = running_max.max(cues[idx].end_ms);
            prefix_max_end_ms.push(running_max);
        }

        Ok(Self {
            renderer,
            cues,
            sorted_order,
            prefix_max_end_ms,
            style,
            color_matrix,
            config,
            locked_geometry: None,
            locked_fps: None,
            cache: HashMap::new(),
            cache_bytes: 0,
            access_tick: 0,
        })
    }

    /// Creates a [`SubtitleBurner`] from a validated [`SubtitleRecipe`] using default
    /// [`BurnerConfig`].
    ///
    /// Validates that the recipe's dimensions fit within `renderer.limits()` and locks
    /// the burner to the recipe's declared `(width, height)` and `(fps_num, fps_den)` for
    /// reproducible burns.
    pub fn from_recipe(
        renderer: FontRenderer,
        recipe: SubtitleRecipe,
    ) -> Result<Self, SubrenderError> {
        Self::from_recipe_with_config(renderer, recipe, BurnerConfig::default())
    }

    /// Creates a [`SubtitleBurner`] from a validated [`SubtitleRecipe`] with explicit
    /// [`BurnerConfig`].
    pub fn from_recipe_with_config(
        renderer: FontRenderer,
        recipe: SubtitleRecipe,
        config: BurnerConfig,
    ) -> Result<Self, SubrenderError> {
        recipe.validate()?;
        let limits = renderer.limits();
        if recipe.width > limits.max_frame_width {
            return Err(SubrenderError::ResourceLimitExceeded {
                what: "frame_width",
                actual: recipe.width as usize,
                limit: limits.max_frame_width as usize,
            });
        }
        if recipe.height > limits.max_frame_height {
            return Err(SubrenderError::ResourceLimitExceeded {
                what: "frame_height",
                actual: recipe.height as usize,
                limit: limits.max_frame_height as usize,
            });
        }
        let mut burner = Self::new_with_config(
            renderer,
            recipe.cues,
            recipe.style,
            recipe.color_matrix,
            config,
        )?;
        burner.locked_geometry = Some((recipe.width, recipe.height));
        burner.locked_fps = Some((recipe.fps_num, recipe.fps_den));
        Ok(burner)
    }

    /// Returns the number of cached rendered overlays currently held.
    #[must_use]
    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    /// Returns the total estimated byte footprint currently held by the overlay cache.
    #[must_use]
    pub const fn cache_bytes(&self) -> usize {
        self.cache_bytes
    }

    /// Returns the active [`BurnerConfig`].
    #[must_use]
    pub const fn config(&self) -> BurnerConfig {
        self.config
    }

    /// Clears all cached rendered overlays and releases hash-table capacity.
    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.cache.shrink_to_fit();
        self.cache_bytes = 0;
    }

    /// Returns a slice of all cues loaded in this burner (in original input order).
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

    /// Returns all cues active at `frame_index` for `fps_num / fps_den` FPS in their
    /// original input order.
    pub fn active_cues_at_frame(
        &self,
        frame_index: usize,
        fps_num: u32,
        fps_den: u32,
    ) -> Result<Vec<&Cue>, SubrenderError> {
        let indices = self.find_active_indices_at_frame(frame_index, fps_num, fps_den)?;
        Ok(indices.into_iter().map(|i| &self.cues[i]).collect())
    }

    /// Burns all cues active at `frame_index` (`fps_num / fps_den` FPS) onto `planes`.
    ///
    /// If this burner was constructed via [`SubtitleBurner::from_recipe`], verifies that
    /// `(planes.width, planes.height)` and `(fps_num, fps_den)` match the recipe.
    /// Prepares and validates all active overlays before modifying any destination pixel.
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
        if let Some((exp_num, exp_den)) = self.locked_fps {
            if (fps_num, fps_den) != (exp_num, exp_den) {
                return Err(SubrenderError::RecipeMismatch(format!(
                    "frame rate {fps_num}/{fps_den} does not match recipe frame rate {exp_num}/{exp_den}"
                )));
            }
        }
        self.check_planes_geometry(planes)?;

        let active_indices = self.find_active_indices_at_frame(frame_index, fps_num, fps_den)?;
        self.burn_cue_indices(&active_indices, planes)
    }

    /// Burns all cues active at timestamp `t_ms` onto `planes`.
    ///
    /// If this burner was constructed via [`SubtitleBurner::from_recipe`], verifies that
    /// `(planes.width, planes.height)` match the recipe.
    pub fn burn_ms_yuv420(
        &mut self,
        t_ms: u64,
        planes: &mut Yuv420PlanesMut<'_>,
    ) -> Result<Option<DirtyRegion>, SubrenderError> {
        self.check_planes_geometry(planes)?;

        let active_indices = self.find_active_indices_at_ms(t_ms)?;
        self.burn_cue_indices(&active_indices, planes)
    }

    fn check_planes_geometry(&self, planes: &Yuv420PlanesMut<'_>) -> Result<(), SubrenderError> {
        planes.validate()?;
        if let Some((exp_w, exp_h)) = self.locked_geometry {
            if planes.width != exp_w as usize || planes.height != exp_h as usize {
                return Err(SubrenderError::RecipeMismatch(format!(
                    "frame dimensions {}x{} do not match recipe dimensions {exp_w}x{exp_h}",
                    planes.width, planes.height
                )));
            }
        }
        Ok(())
    }

    fn find_active_indices_at_ms(&self, t_ms: u64) -> Result<Vec<usize>, SubrenderError> {
        let upper = self
            .sorted_order
            .partition_point(|&idx| self.cues[idx].start_ms <= t_ms);
        let mut active = Vec::new();
        let mut pos = upper;
        while pos > 0 {
            if self.prefix_max_end_ms[pos - 1] <= t_ms {
                break;
            }
            let idx = self.sorted_order[pos - 1];
            if self.cues[idx].active_at_ms(t_ms) {
                active.push(idx);
                if active.len() > self.config.max_active_cues {
                    return Err(SubrenderError::ResourceLimitExceeded {
                        what: "active_cues",
                        actual: active.len(),
                        limit: self.config.max_active_cues,
                    });
                }
            }
            pos -= 1;
        }
        active.sort_unstable();
        Ok(active)
    }

    fn find_active_indices_at_frame(
        &self,
        frame_index: usize,
        fps_num: u32,
        fps_den: u32,
    ) -> Result<Vec<usize>, SubrenderError> {
        let t_floor = frame_timestamp_ms(frame_index, fps_num, fps_den)?;
        let upper = self
            .sorted_order
            .partition_point(|&idx| self.cues[idx].start_ms <= t_floor);
        let mut active = Vec::new();
        let mut pos = upper;
        while pos > 0 {
            if self.prefix_max_end_ms[pos - 1] <= t_floor {
                break;
            }
            let idx = self.sorted_order[pos - 1];
            if self.cues[idx].active_at_frame(frame_index, fps_num, fps_den)? {
                active.push(idx);
                if active.len() > self.config.max_active_cues {
                    return Err(SubrenderError::ResourceLimitExceeded {
                        what: "active_cues",
                        actual: active.len(),
                        limit: self.config.max_active_cues,
                    });
                }
            }
            pos -= 1;
        }
        active.sort_unstable();
        Ok(active)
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

        // Phase 1 (Atomic): Prepare and validate ALL active overlays before touching `planes`.
        // Each slot holds either a cloned/owned overlay (when uncached) or an index to look up
        // in the cache. To keep borrow lifetimes simple and still avoid cloning on cache hits,
        // we first ensure cacheable entries are populated (with eviction disabled for entries
        // needed by the current frame), and store uncached overlays in `uncached`.
        enum PreparedSlot {
            Cached(usize),
            Uncached(usize),
        }

        let mut slots = Vec::with_capacity(indices.len());
        let mut uncached: Vec<RenderedOverlay> = Vec::new();
        let mut frame_overlay_bytes: usize = 0;
        // Track keys rendered/touched in this frame so we don't evict an entry needed by this
        // same frame before Phase 2 blends it!
        let frame_tick_start = self.access_tick.wrapping_add(1);

        for &idx in indices {
            let alignment = self.cues[idx].align.unwrap_or(self.style.alignment);
            let lookup = CacheKeyRef {
                text: self.cues[idx].text.as_str(),
                alignment,
                frame_width,
                frame_height,
            };

            // Zero-allocation cache hit check.
            if let Some(entry) = self.cache.get_mut(&lookup as &dyn CacheKeyLookup) {
                frame_overlay_bytes = frame_overlay_bytes
                    .checked_add(entry.overlay.rgba.len())
                    .ok_or(SubrenderError::ResourceLimitExceeded {
                        what: "frame_overlay_bytes",
                        actual: usize::MAX,
                        limit: self.config.max_frame_overlay_bytes,
                    })?;
                if frame_overlay_bytes > self.config.max_frame_overlay_bytes {
                    return Err(SubrenderError::ResourceLimitExceeded {
                        what: "frame_overlay_bytes",
                        actual: frame_overlay_bytes,
                        limit: self.config.max_frame_overlay_bytes,
                    });
                }
                self.access_tick = self.access_tick.wrapping_add(1);
                entry.last_used = self.access_tick;
                slots.push(PreparedSlot::Cached(idx));
                continue;
            }

            // Cache miss: render the cue now (if this fails, `planes` is still untouched!).
            let mut effective_style = self.style.clone();
            effective_style.alignment = alignment;
            let overlay = self.renderer.render_cue(
                self.cues[idx].text.as_str(),
                frame_width,
                frame_height,
                &effective_style,
            )?;
            overlay.validate()?;

            frame_overlay_bytes = frame_overlay_bytes.checked_add(overlay.rgba.len()).ok_or(
                SubrenderError::ResourceLimitExceeded {
                    what: "frame_overlay_bytes",
                    actual: usize::MAX,
                    limit: self.config.max_frame_overlay_bytes,
                },
            )?;
            if frame_overlay_bytes > self.config.max_frame_overlay_bytes {
                return Err(SubrenderError::ResourceLimitExceeded {
                    what: "frame_overlay_bytes",
                    actual: frame_overlay_bytes,
                    limit: self.config.max_frame_overlay_bytes,
                });
            }

            let entry_bytes = estimate_entry_bytes(&self.cues[idx].text, &overlay);
            let can_cache = self.config.max_cache_bytes > 0
                && entry_bytes <= self.config.max_cache_entry_bytes
                && entry_bytes <= self.config.max_cache_bytes;

            if can_cache && self.evict_for(entry_bytes, frame_tick_start) {
                self.access_tick = self.access_tick.wrapping_add(1);
                let key = CacheKey {
                    text: self.cues[idx].text.clone(),
                    alignment,
                    frame_width,
                    frame_height,
                };
                self.cache_bytes += entry_bytes;
                self.cache.insert(
                    key,
                    CacheEntry {
                        overlay,
                        bytes: entry_bytes,
                        last_used: self.access_tick,
                    },
                );
                slots.push(PreparedSlot::Cached(idx));
            } else {
                let u_idx = uncached.len();
                uncached.push(overlay);
                slots.push(PreparedSlot::Uncached(u_idx));
            }
        }

        // Phase 2: Collect immutable references to all prepared overlays and composite atomically.
        let mut overlay_refs: Vec<&RenderedOverlay> = Vec::with_capacity(slots.len());
        for slot in &slots {
            match *slot {
                PreparedSlot::Cached(idx) => {
                    let alignment = self.cues[idx].align.unwrap_or(self.style.alignment);
                    let lookup = CacheKeyRef {
                        text: self.cues[idx].text.as_str(),
                        alignment,
                        frame_width,
                        frame_height,
                    };
                    let entry = &self.cache[&lookup as &dyn CacheKeyLookup];
                    overlay_refs.push(&entry.overlay);
                }
                PreparedSlot::Uncached(u_idx) => {
                    overlay_refs.push(&uncached[u_idx]);
                }
            }
        }

        blend_overlays_yuv420_with_limit(
            planes,
            &overlay_refs,
            self.color_matrix,
            self.renderer.limits().max_overlay_pixels,
        )
    }

    /// Evicts least-recently-used cache entries (strictly older than `protected_tick`) until
    /// `self.cache_bytes + needed <= self.config.max_cache_bytes`. Returns `true` if space
    /// was secured, or `false` if only entries from the current frame remain.
    fn evict_for(&mut self, needed: usize, protected_tick: u64) -> bool {
        while self.cache_bytes.saturating_add(needed) > self.config.max_cache_bytes {
            let victim = self
                .cache
                .iter()
                .filter(|(_, e)| e.last_used < protected_tick)
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone());

            match victim {
                Some(key) => {
                    if let Some(removed) = self.cache.remove(&key) {
                        self.cache_bytes = self.cache_bytes.saturating_sub(removed.bytes);
                    }
                }
                None => return false,
            }
        }
        true
    }
}

fn estimate_entry_bytes(text: &str, overlay: &RenderedOverlay) -> usize {
    text.len()
        .saturating_add(overlay.rgba.capacity())
        .saturating_add(std::mem::size_of::<CacheKey>() + std::mem::size_of::<CacheEntry>())
}

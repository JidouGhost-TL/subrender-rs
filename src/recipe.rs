use serde::{Deserialize, Serialize};

use crate::cue::Cue;
use crate::error::SubrenderError;
use crate::raster::SubtitleStyle;
use crate::yuv::ColorMatrix;

/// Current versioned schema identifier for `.subrecipe` JSON documents.
pub const RECIPE_SCHEMA: &str = "subrender.recipe/1";

/// Versioned `.subrecipe` JSON document describing a complete subtitle burn-in job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubtitleRecipe {
    /// Schema identifier; must equal [`RECIPE_SCHEMA`] (`"subrender.recipe/1"`).
    pub schema: String,
    /// Optional lowercase hex SHA-256 digest of the source subtitle file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    /// Target video frame rate numerator (must be `> 0`).
    pub fps_num: u32,
    /// Target video frame rate denominator (must be `> 0`).
    pub fps_den: u32,
    /// Target video frame width in pixels (must be `> 0`).
    pub width: u32,
    /// Target video frame height in pixels (must be `> 0`).
    pub height: u32,
    /// Color matrix used when compositing overlays onto YUV420p frames.
    pub color_matrix: ColorMatrix,
    /// Default visual style applied to cues.
    pub style: SubtitleStyle,
    /// Ordered list of timed subtitle cues.
    pub cues: Vec<Cue>,
}

impl SubtitleRecipe {
    /// Creates a new [`SubtitleRecipe`] stamped with [`RECIPE_SCHEMA`].
    #[must_use]
    pub fn new(
        width: u32,
        height: u32,
        fps_num: u32,
        fps_den: u32,
        color_matrix: ColorMatrix,
        style: SubtitleStyle,
        cues: Vec<Cue>,
    ) -> Self {
        Self {
            schema: RECIPE_SCHEMA.to_string(),
            source_sha256: None,
            fps_num,
            fps_den,
            width,
            height,
            color_matrix,
            style,
            cues,
        }
    }

    /// Validates the recipe schema version, frame rate, dimensions, optional SHA-256,
    /// style parameters, and every cue range.
    pub fn validate(&self) -> Result<(), SubrenderError> {
        if self.schema != RECIPE_SCHEMA {
            return Err(SubrenderError::InvalidRecipe(format!(
                "unsupported schema '{}', expected '{RECIPE_SCHEMA}'",
                self.schema
            )));
        }
        if let Some(ref hash) = self.source_sha256 {
            if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(SubrenderError::InvalidRecipe(format!(
                    "source_sha256 must be 64 hexadecimal characters, got '{hash}'"
                )));
            }
        }
        if self.fps_num == 0 || self.fps_den == 0 {
            return Err(SubrenderError::InvalidFrameRate {
                fps_num: self.fps_num,
                fps_den: self.fps_den,
            });
        }
        if self.width == 0 || self.height == 0 {
            return Err(SubrenderError::InvalidDimensions {
                width: self.width,
                height: self.height,
                reason: "recipe width and height must be non-zero".to_string(),
            });
        }
        self.style.validate()?;
        for cue in &self.cues {
            cue.validate()?;
        }
        Ok(())
    }

    /// Parses and validates a `.subrecipe` JSON string.
    pub fn from_json_str(json: &str) -> Result<Self, SubrenderError> {
        let recipe: Self = serde_json::from_str(json)?;
        recipe.validate()?;
        Ok(recipe)
    }

    /// Validates and serializes this recipe to compact JSON.
    pub fn to_json_string(&self) -> Result<String, SubrenderError> {
        self.validate()?;
        Ok(serde_json::to_string(self)?)
    }

    /// Validates and serializes this recipe to pretty-printed JSON.
    pub fn to_json_string_pretty(&self) -> Result<String, SubrenderError> {
        self.validate()?;
        Ok(serde_json::to_string_pretty(self)?)
    }
}

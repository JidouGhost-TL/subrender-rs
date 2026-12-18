use serde::{Deserialize, Serialize};

use crate::cue::{Cue, ParseLimits};
use crate::error::SubrenderError;
use crate::raster::SubtitleStyle;
use crate::yuv::ColorMatrix;

/// Current versioned schema identifier for `.subrecipe` JSON documents.
pub const RECIPE_SCHEMA: &str = "subrender.recipe/1";

/// Versioned `.subrecipe` JSON document describing a complete YUV420p subtitle burn-in job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubtitleRecipe {
    /// Schema identifier; must equal [`RECIPE_SCHEMA`] (`"subrender.recipe/1"`).
    pub schema: String,
    /// Optional 64-character lowercase hexadecimal SHA-256 digest of the source subtitle file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    /// Target video frame rate numerator (must be `> 0`).
    pub fps_num: u32,
    /// Target video frame rate denominator (must be `> 0`).
    pub fps_den: u32,
    /// Target video frame width in pixels (must be non-zero and even for YUV420p).
    pub width: u32,
    /// Target video frame height in pixels (must be non-zero and even for YUV420p).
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

    /// Validates the recipe schema version, frame rate, even YUV420p dimensions,
    /// optional lowercase SHA-256, style parameters, and every cue range.
    pub fn validate(&self) -> Result<(), SubrenderError> {
        if self.schema != RECIPE_SCHEMA {
            return Err(SubrenderError::InvalidRecipe(format!(
                "unsupported schema '{}', expected '{RECIPE_SCHEMA}'",
                self.schema
            )));
        }
        if let Some(ref hash) = self.source_sha256 {
            if hash.len() != 64
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(SubrenderError::InvalidRecipe(format!(
                    "source_sha256 must be 64 lowercase hexadecimal characters, got '{hash}'"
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
        if self.width % 2 != 0 || self.height % 2 != 0 {
            return Err(SubrenderError::InvalidDimensions {
                width: self.width,
                height: self.height,
                reason: "recipe width and height must be even for YUV420p".to_string(),
            });
        }
        self.style.validate()?;
        for cue in &self.cues {
            cue.validate()?;
        }
        Ok(())
    }

    /// Validates this recipe against both semantic rules and [`ParseLimits`].
    pub fn validate_with_limits(&self, limits: &ParseLimits) -> Result<(), SubrenderError> {
        self.validate()?;
        if self.cues.len() > limits.max_cues {
            return Err(SubrenderError::ResourceLimitExceeded {
                what: "cues",
                actual: self.cues.len(),
                limit: limits.max_cues,
            });
        }
        let mut total_text_bytes: usize = 0;
        for cue in &self.cues {
            if cue.text.len() > limits.max_cue_text_bytes {
                return Err(SubrenderError::ResourceLimitExceeded {
                    what: "cue_text_bytes",
                    actual: cue.text.len(),
                    limit: limits.max_cue_text_bytes,
                });
            }
            total_text_bytes = total_text_bytes.checked_add(cue.text.len()).ok_or(
                SubrenderError::ResourceLimitExceeded {
                    what: "total_text_bytes",
                    actual: usize::MAX,
                    limit: limits.max_total_text_bytes,
                },
            )?;
            if total_text_bytes > limits.max_total_text_bytes {
                return Err(SubrenderError::ResourceLimitExceeded {
                    what: "total_text_bytes",
                    actual: total_text_bytes,
                    limit: limits.max_total_text_bytes,
                });
            }
        }
        Ok(())
    }

    /// Parses and validates a `.subrecipe` JSON string using default [`ParseLimits`].
    pub fn from_json_str(json: &str) -> Result<Self, SubrenderError> {
        Self::from_json_str_with_limits(json, &ParseLimits::default())
    }

    /// Parses and validates a `.subrecipe` JSON string while enforcing `limits`.
    pub fn from_json_str_with_limits(
        json: &str,
        limits: &ParseLimits,
    ) -> Result<Self, SubrenderError> {
        if json.len() > limits.max_input_bytes {
            return Err(SubrenderError::ResourceLimitExceeded {
                what: "input_bytes",
                actual: json.len(),
                limit: limits.max_input_bytes,
            });
        }
        let recipe: Self = serde_json::from_str(json)?;
        recipe.validate_with_limits(limits)?;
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

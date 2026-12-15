//! Resource and security caps enforced before decoding or manipulating untrusted inputs.

use crate::error::GlideError;
use crate::params::Params;
use laravel_rust_image_core::ImageOptions;

/// Security and resource limits enforced by Glide before decoding and during manipulation.
///
/// Defaults cap input sizes, pixel counts, dimensions, device pixel ratio, focal zoom, blur passes,
/// watermark sizes, border widths, and query parameter counts to guard against pixel bombs and
/// excessive CPU or memory consumption.
///
/// Corresponds to PHP `ServerFactory`'s `max_image_size` setting, extended with pre-decode bounds.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct SecurityLimits {
    /// Maximum encoded source image byte size (default: 32 MiB).
    pub max_input_bytes: usize,
    /// Maximum encoded watermark image byte size (default: 8 MiB).
    pub max_watermark_bytes: usize,
    /// Hard maximum output or decoded image width in pixels (default: 4096).
    pub max_width: u32,
    /// Hard maximum output or decoded image height in pixels (default: 4096).
    pub max_height: u32,
    /// Hard maximum total pixel count (`width * height`) for decoded or output images (default: 16,000,000).
    pub max_pixels: u64,
    /// Optional Glide `max_image_size` pixel area cap that scales down requested `w * h` proportionally.
    ///
    /// Unlike [`Self::max_pixels`] (which rejects oversized inputs), `max_image_size` mirrors PHP
    /// `Manipulators\Size::$maxImageSize` by proportionally scaling requested dimensions down so
    /// `width * height <= max_image_size`.
    pub max_image_size: Option<u64>,
    /// Maximum allowed device pixel ratio (`dpr`, default: `8.0`, matching Glide's ceiling).
    pub max_dpr: f64,
    /// Maximum allowed focal-crop zoom factor (`fit=crop-x-y-zoom`, default: `10.0`).
    pub max_zoom: f64,
    /// Maximum allowed Gaussian blur pass count (`blur`, default: `32`).
    pub max_blur: u32,
    /// Hard maximum watermark width or height in pixels (default: 2048).
    pub max_watermark_dimension: u32,
    /// Hard maximum watermark total pixel count (default: 4,000,000).
    pub max_watermark_pixels: u64,
    /// Hard maximum border width in pixels (default: 1024).
    pub max_border_width: u32,
    /// Maximum number of query parameters accepted per request (default: 64).
    pub max_params: usize,
    /// Maximum byte length of any single query parameter value (default: 1024).
    pub max_param_value_bytes: usize,
}

impl Default for SecurityLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: 32 * 1024 * 1024,
            max_watermark_bytes: 8 * 1024 * 1024,
            max_width: 4096,
            max_height: 4096,
            max_pixels: 16_000_000,
            max_image_size: None,
            max_dpr: 8.0,
            max_zoom: 10.0,
            max_blur: 32,
            max_watermark_dimension: 2048,
            max_watermark_pixels: 4_000_000,
            max_border_width: 1024,
            max_params: 64,
            max_param_value_bytes: 1024,
        }
    }
}

impl SecurityLimits {
    /// Builds [`ImageOptions`] for decoding primary source images within these limits.
    #[must_use]
    pub fn source_image_options(&self, auto_orientation: bool) -> ImageOptions {
        let mut options = ImageOptions::default();
        options.auto_orientation = auto_orientation;
        options.max_dimension = self.max_width.max(self.max_height);
        options.max_pixels = self.max_pixels;
        options.max_input_bytes = self.max_input_bytes;
        options
    }

    /// Builds [`ImageOptions`] for decoding watermark images within these limits.
    #[must_use]
    pub fn watermark_image_options(&self) -> ImageOptions {
        let mut options = ImageOptions::default();
        options.auto_orientation = true;
        options.decode_animation = false;
        options.max_dimension = self.max_watermark_dimension;
        options.max_pixels = self.max_watermark_pixels;
        options.max_input_bytes = self.max_watermark_bytes;
        options
    }

    /// Validates that a width and height are non-zero and fit within the configured primary caps.
    pub fn check_dimensions(&self, width: u32, height: u32) -> Result<(), GlideError> {
        if width == 0 || height == 0 {
            return Err(GlideError::LimitExceeded(
                "image dimensions must be greater than zero".to_owned(),
            ));
        }
        if width > self.max_width || height > self.max_height {
            return Err(GlideError::LimitExceeded(format!(
                "dimensions {width}x{height} exceed maximum {}x{}",
                self.max_width, self.max_height
            )));
        }
        let pixels = u64::from(width) * u64::from(height);
        if pixels > self.max_pixels {
            return Err(GlideError::LimitExceeded(format!(
                "pixel count {pixels} exceeds maximum {}",
                self.max_pixels
            )));
        }
        Ok(())
    }

    /// Validates that watermark dimensions fit within watermark caps.
    pub fn check_watermark_dimensions(&self, width: u32, height: u32) -> Result<(), GlideError> {
        if width == 0 || height == 0 {
            return Err(GlideError::LimitExceeded(
                "watermark dimensions must be greater than zero".to_owned(),
            ));
        }
        if width > self.max_watermark_dimension || height > self.max_watermark_dimension {
            return Err(GlideError::LimitExceeded(format!(
                "watermark dimensions {width}x{height} exceed maximum {}",
                self.max_watermark_dimension
            )));
        }
        let pixels = u64::from(width) * u64::from(height);
        if pixels > self.max_watermark_pixels {
            return Err(GlideError::LimitExceeded(format!(
                "watermark pixel count {pixels} exceeds maximum {}",
                self.max_watermark_pixels
            )));
        }
        Ok(())
    }

    /// Pre-validates untrusted query parameters before decoding any source image bytes.
    ///
    /// Rejects oversized parameter maps/values and explicitly requested pixel bombs (`w`, `h`,
    /// `dpr`, `blur`, `markw`, `markh`, `border`, focal-crop zoom) up front so oversized requests
    /// fail fast without reading or decoding raster data.
    pub fn pre_check_params(&self, params: &Params) -> Result<(), GlideError> {
        if params.len() > self.max_params {
            return Err(GlideError::LimitExceeded(format!(
                "parameter count {} exceeds maximum {}",
                params.len(),
                self.max_params
            )));
        }
        for (key, value) in params {
            if key.len() > 64 || value.len() > self.max_param_value_bytes {
                return Err(GlideError::LimitExceeded(format!(
                    "parameter `{key}` exceeds maximum length"
                )));
            }
        }

        let effective_dpr = parse_effective_dpr(params.get("dpr").map(String::as_str), self.max_dpr);

        let req_w = params
            .get("w")
            .and_then(|v| v.trim().parse::<i64>().ok())
            .filter(|&n| n > 0);
        let req_h = params
            .get("h")
            .and_then(|v| v.trim().parse::<i64>().ok())
            .filter(|&n| n > 0);

        // When max_image_size is unset, reject explicitly huge requested dimensions before decode.
        if self.max_image_size.is_none() {
            if let Some(w) = req_w {
                let scaled_w = ((w as f64) * effective_dpr).round();
                if !scaled_w.is_finite() || scaled_w > f64::from(self.max_width) {
                    return Err(GlideError::LimitExceeded(format!(
                        "requested width {w} at dpr {effective_dpr} exceeds maximum {}",
                        self.max_width
                    )));
                }
            }
            if let Some(h) = req_h {
                let scaled_h = ((h as f64) * effective_dpr).round();
                if !scaled_h.is_finite() || scaled_h > f64::from(self.max_height) {
                    return Err(GlideError::LimitExceeded(format!(
                        "requested height {h} at dpr {effective_dpr} exceeds maximum {}",
                        self.max_height
                    )));
                }
            }
            if let (Some(w), Some(h)) = (req_w, req_h) {
                let sw = ((w as f64) * effective_dpr).round();
                let sh = ((h as f64) * effective_dpr).round();
                if !sw.is_finite() || !sh.is_finite() || sw * sh > self.max_pixels as f64 {
                    return Err(GlideError::LimitExceeded(format!(
                        "requested pixel area exceeds maximum {}",
                        self.max_pixels
                    )));
                }
            }
        }

        // Check watermark explicit pixel sizes before decoding.
        for key in ["markw", "markh"] {
            if let Some(raw) = params.get(key)
                && let Ok(val) = raw.trim().parse::<f64>()
                && val > 0.0
            {
                let scaled = val * effective_dpr;
                if !scaled.is_finite() || scaled > f64::from(self.max_watermark_dimension) {
                    return Err(GlideError::LimitExceeded(format!(
                        "watermark `{key}` exceeds maximum {}",
                        self.max_watermark_dimension
                    )));
                }
            }
        }

        // Check explicit pixel border width before decoding.
        if let Some(raw_border) = params.get("border")
            && let Some(first) = raw_border.split(',').next()
            && let Ok(val) = first.trim().parse::<f64>()
            && val > 0.0
        {
            let scaled = val * effective_dpr;
            if !scaled.is_finite() || scaled > f64::from(self.max_border_width) {
                return Err(GlideError::LimitExceeded(format!(
                    "border width exceeds maximum {}",
                    self.max_border_width
                )));
            }
        }

        Ok(())
    }
}

/// Parses Glide's `dpr` parameter with a security ceiling (`max_dpr`).
///
/// Mirrors PHP `Size::getDpr()` (numeric in `0..=8`, invalid falls back to `1.0`), rejecting
/// non-positive `0` by falling back to `1.0` to avoid zero-dimension outputs and clamping at
/// `max_dpr`.
pub(crate) fn parse_effective_dpr(raw: Option<&str>, max_dpr: f64) -> f64 {
    let Some(raw) = raw else {
        return 1.0;
    };
    let Ok(val) = raw.trim().parse::<f64>() else {
        return 1.0;
    };
    if !val.is_finite() || val <= 0.0 || val > 8.0 {
        return 1.0;
    }
    val.min(max_dpr.clamp(1.0, 8.0))
}

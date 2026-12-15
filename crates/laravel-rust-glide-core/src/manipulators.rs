//! Glide image manipulation pipeline (`Orientation`, `Crop`, `Size`, `Brightness`, `Contrast`,
//! `Gamma`, `Sharpen`, `Filter`, `Flip`, `Blur`, `Pixelate`, `Watermark`, `Background`, `Border`)
//! and [`Encoder`], built on `laravel-rust-image-core`.

use std::io::Cursor;

use image::codecs::gif::{GifDecoder, GifEncoder, Repeat};
use image::codecs::png::PngEncoder;
use image::metadata::LoopCount;
use image::{
    AnimationDecoder as _, ExtendedColorType, Frame, ImageEncoder as _, ImageFormat, ImageReader, Rgba,
    RgbaImage,
};
use laravel_rust_image_core::{Alignment, Color as ImageColor, EncodedImage, Format, Image, ImageManager};

use crate::color::GlideColor;
use crate::dimension::Dimension;
use crate::error::GlideError;
use crate::limits::{SecurityLimits, parse_effective_dpr};
use crate::params::{Params, parse_php_numeric};
use crate::path::resolve_watermark_path;
use crate::storage::{NoStorage, Storage};

/// Global Glide API parameters accepted by `Api::getApiParams()`.
pub const GLOBAL_API_PARAMS: &[&str] = &["p", "q", "fm", "s"];

/// Complete list of API parameters recognized by the default Glide 4.2.1 manipulator stack.
pub const DEFAULT_API_PARAMS: &[&str] = &[
    "p",
    "q",
    "fm",
    "s",
    "or",
    "crop",
    "w",
    "h",
    "fit",
    "dpr",
    "bri",
    "con",
    "gam",
    "sharp",
    "filt",
    "flip",
    "blur",
    "pixel",
    "mark",
    "markw",
    "markh",
    "markx",
    "marky",
    "markpad",
    "markfit",
    "markpos",
    "markalpha",
    "bg",
    "border",
];

/// Image manipulation pipeline corresponding to PHP `League\Glide\Api\Api`.
#[derive(Clone, Debug)]
pub struct Api {
    limits: SecurityLimits,
    watermarks_path_prefix: String,
}

impl Default for Api {
    fn default() -> Self {
        Self::new(SecurityLimits::default())
    }
}

impl Api {
    /// Creates a new manipulation API with the given [`SecurityLimits`].
    #[must_use]
    pub fn new(limits: SecurityLimits) -> Self {
        Self {
            limits,
            watermarks_path_prefix: String::new(),
        }
    }

    /// Sets the watermark path prefix (`watermarks_path_prefix`).
    #[must_use]
    pub fn with_watermarks_path_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.watermarks_path_prefix = prefix.into().trim_matches('/').to_owned();
        self
    }

    /// Returns the active [`SecurityLimits`].
    #[must_use]
    pub const fn limits(&self) -> &SecurityLimits {
        &self.limits
    }

    /// Returns the list of recognized Glide API parameters (`Api::getApiParams`).
    #[must_use]
    pub const fn api_params(&self) -> &'static [&'static str] {
        DEFAULT_API_PARAMS
    }

    /// Runs the full Glide manipulation pipeline without watermark storage (`Api::run`).
    pub fn run(&self, source: &[u8], params: &Params) -> Result<EncodedImage, GlideError> {
        self.run_with_watermarks(source, params, &NoStorage)
    }

    /// Runs the full Glide manipulation pipeline, loading watermarks from `watermarks` when `mark` is set.
    pub fn run_with_watermarks<W: Storage>(
        &self,
        source: &[u8],
        params: &Params,
        watermarks: &W,
    ) -> Result<EncodedImage, GlideError> {
        // Pre-validate parameter limits before decoding any untrusted bytes.
        self.limits.pre_check_params(params)?;

        // Pre-validate output format before doing expensive image decoding/manipulation.
        let requested_fm = params.get("fm").map(String::as_str);
        if let Some(fm) = requested_fm
            && !fm.is_empty()
        {
            resolve_explicit_format(fm)?;
        }

        // Enforce asymmetric width/height and pixel caps from encoded headers before allocating
        // pixel buffers (accounting for EXIF auto-orientation when present).
        pre_check_source_header(source, &self.limits)?;

        let manager = ImageManager::new(self.limits.source_image_options(true));
        let mut image = manager.read(source)?;
        let origin_format = image.source_format();
        let target_format = resolve_format(requested_fm, origin_format)?;
        let preserve_animation = image.is_animated() && target_format == Format::Gif;

        // Enforce primary width/height/pixel limits on decoded image.
        self.limits.check_dimensions(image.width(), image.height())?;

        // 1. Orientation (`or`)
        apply_orientation(&mut image, params)?;

        // 2. Crop (`crop`)
        apply_crop(&mut image, params)?;

        // 3. Size (`w`, `h`, `fit`, `dpr`, `max_image_size`)
        apply_size(&mut image, params, &self.limits)?;

        // 4. Brightness (`bri`)
        apply_brightness(&mut image, params);

        // 5. Contrast (`con`)
        apply_contrast(&mut image, params);

        // 6 & 7. Gamma (`gam`) and Sharpen (`sharp`) — fused into one RGBA pass when both apply
        // so animated GIFs do not suffer an extra intermediate palette quantization.
        apply_gamma_and_sharpen(&mut image, params, &manager, preserve_animation)?;

        // 8. Filter (`filt`)
        apply_filter(&mut image, params);

        // 9. Flip (`flip`)
        apply_flip(&mut image, params);

        // 10. Blur (`blur`)
        apply_blur(&mut image, params, &self.limits);

        // 11. Pixelate (`pixel`)
        apply_pixelate(&mut image, params, &manager, preserve_animation)?;

        // 12. Watermark (`mark*`)
        apply_watermark(
            &mut image,
            params,
            watermarks,
            &self.watermarks_path_prefix,
            &self.limits,
        )?;

        // 13. Background (`bg`)
        apply_background(&mut image, params, &manager)?;

        // 14. Border (`border`)
        apply_border(&mut image, params, &manager, &self.limits)?;

        // 15. Encode (`fm`, `q`)
        encode_image(&image, origin_format, params)
    }

    /// Runs the pipeline with an optional pre-loaded watermark buffer (used by async storage adapters).
    pub fn run_with_watermark_bytes(
        &self,
        source: &[u8],
        params: &Params,
        watermark_bytes: Option<&[u8]>,
    ) -> Result<EncodedImage, GlideError> {
        let storage = SingleWatermarkStorage {
            bytes: watermark_bytes,
            expected_path: params
                .get("mark")
                .filter(|m| !m.is_empty())
                .map(|m| resolve_watermark_path(m, &self.watermarks_path_prefix))
                .transpose()?,
        };
        self.run_with_watermarks(source, params, &storage)
    }
}

struct SingleWatermarkStorage<'a> {
    bytes: Option<&'a [u8]>,
    expected_path: Option<String>,
}

impl Storage for SingleWatermarkStorage<'_> {
    fn exists(&self, path: &str) -> Result<bool, GlideError> {
        Ok(self.bytes.is_some() && self.expected_path.as_deref() == Some(path))
    }

    fn read_bounded(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, GlideError> {
        if self.expected_path.as_deref() != Some(path) {
            return Err(GlideError::FileNotFound(path.to_owned()));
        }
        let Some(bytes) = self.bytes else {
            return Err(GlideError::FileNotFound(path.to_owned()));
        };
        if bytes.len() > max_bytes {
            return Err(GlideError::LimitExceeded(format!(
                "watermark size {} exceeds maximum {max_bytes} bytes",
                bytes.len()
            )));
        }
        Ok(bytes.to_vec())
    }

    fn write(&self, _path: &str, _bytes: &[u8]) -> Result<(), GlideError> {
        Err(GlideError::Filesystem("read-only watermark buffer".to_owned()))
    }

    fn delete_dir(&self, _path: &str) -> Result<(), GlideError> {
        Err(GlideError::Filesystem("read-only watermark buffer".to_owned()))
    }
}

/// Resolves the output [`Format`] for `fm`, matching PHP `Api\Encoder::getFormat()`.
pub fn resolve_format(fm: Option<&str>, origin_format: Option<Format>) -> Result<Format, GlideError> {
    if let Some(raw) = fm
        && !raw.is_empty()
    {
        return resolve_explicit_format(raw);
    }

    match origin_format {
        Some(Format::Jpeg) => Ok(Format::Jpeg),
        Some(Format::Png) => Ok(Format::Png),
        Some(Format::Gif) => Ok(Format::Gif),
        Some(Format::Webp) => Ok(Format::Webp),
        Some(Format::Avif) => {
            #[cfg(feature = "avif")]
            {
                Ok(Format::Avif)
            }
            #[cfg(not(feature = "avif"))]
            {
                Err(GlideError::UnsupportedFormat(
                    "avif encoding requires the `avif` Cargo feature".to_owned(),
                ))
            }
        }
        _ => Ok(Format::Jpeg),
    }
}

pub(crate) fn resolve_explicit_format_for_precheck(raw: &str) -> Result<Format, GlideError> {
    resolve_explicit_format(raw)
}

pub(crate) fn parse_focal_zoom_for_precheck(raw: Option<&str>) -> Option<f64> {
    match parse_fit_mode(raw) {
        FitMode::CropFocal { zoom, .. } => Some(zoom),
        _ => None,
    }
}

fn pre_check_source_header(source: &[u8], limits: &SecurityLimits) -> Result<(), GlideError> {
    if source.len() > limits.max_input_bytes {
        return Err(GlideError::LimitExceeded(format!(
            "source image size {} exceeds maximum {} bytes",
            source.len(),
            limits.max_input_bytes
        )));
    }
    let Ok(reader) = ImageReader::new(Cursor::new(source)).with_guessed_format() else {
        return Ok(());
    };
    let guessed = reader.format();
    // `into_dimensions()` inspects only fixed-size container headers without parsing or
    // allocating untrusted EXIF/WebP metadata chunks; full container/EXIF validation is
    // performed immediately afterward by `laravel-rust-image-core::ImageManager::read`.
    let Ok((raw_w, raw_h)) = reader.into_dimensions() else {
        return Ok(());
    };
    if raw_w == 0 || raw_h == 0 {
        return Err(GlideError::LimitExceeded(
            "image dimensions must be greater than zero".to_owned(),
        ));
    }
    let pixels = u64::from(raw_w) * u64::from(raw_h);
    if pixels > limits.max_pixels {
        return Err(GlideError::LimitExceeded(format!(
            "pixel count {pixels} exceeds maximum {}",
            limits.max_pixels
        )));
    }
    // Orientation-invariant asymmetric bounds: no 90/270-degree EXIF rotation can satisfy
    // `max_width x max_height` if the smaller side exceeds min(max_w, max_h) or the larger
    // side exceeds max(max_w, max_h).
    let max_axis = limits.max_width.max(limits.max_height);
    let min_axis = limits.max_width.min(limits.max_height);
    if raw_w.max(raw_h) > max_axis || raw_w.min(raw_h) > min_axis {
        return Err(GlideError::LimitExceeded(format!(
            "dimensions {raw_w}x{raw_h} exceed maximum {}x{}",
            limits.max_width, limits.max_height
        )));
    }
    // For formats without EXIF rotation, enforce exact axis order immediately before decode.
    if matches!(
        guessed,
        Some(ImageFormat::Png | ImageFormat::Gif | ImageFormat::Bmp)
    ) {
        limits.check_dimensions(raw_w, raw_h)?;
    }
    Ok(())
}

fn pre_check_watermark_header(wm_bytes: &[u8], limits: &SecurityLimits) -> Result<(), GlideError> {
    if wm_bytes.len() > limits.max_watermark_bytes {
        return Err(GlideError::LimitExceeded(format!(
            "watermark size {} exceeds maximum {} bytes",
            wm_bytes.len(),
            limits.max_watermark_bytes
        )));
    }
    let Ok(reader) = ImageReader::new(Cursor::new(wm_bytes)).with_guessed_format() else {
        return Ok(());
    };
    let Ok((raw_w, raw_h)) = reader.into_dimensions() else {
        return Ok(());
    };
    limits.check_watermark_dimensions(raw_w, raw_h)
}

fn resolve_explicit_format(raw: &str) -> Result<Format, GlideError> {
    match raw.to_ascii_lowercase().as_str() {
        "jpg" | "pjpg" => Ok(Format::Jpeg),
        "png" => Ok(Format::Png),
        "gif" => Ok(Format::Gif),
        "webp" => Ok(Format::Webp),
        "avif" => {
            #[cfg(feature = "avif")]
            {
                Ok(Format::Avif)
            }
            #[cfg(not(feature = "avif"))]
            {
                Err(GlideError::UnsupportedFormat(
                    "avif encoding requires the `avif` Cargo feature".to_owned(),
                ))
            }
        }
        "tiff" | "heic" | "jxl" => Err(GlideError::UnsupportedFormat(raw.to_ascii_lowercase())),
        other => Err(GlideError::InvalidFormat(other.to_owned())),
    }
}

/// Resolves Glide's quality parameter `q`, matching PHP `Api\Encoder::getQuality()`.
///
/// Accepts numeric values in `0..=100` (truncated to integer); defaults to `85` when missing or invalid.
#[must_use]
pub fn resolve_quality(q: Option<&str>) -> u8 {
    const DEFAULT_QUALITY: u8 = 85;
    let Some(raw) = q else {
        return DEFAULT_QUALITY;
    };
    let Some(val) = parse_php_numeric(raw) else {
        return DEFAULT_QUALITY;
    };
    if !(0.0..=100.0).contains(&val) {
        return DEFAULT_QUALITY;
    }
    val as u8
}

/// Detects the MIME type from encoded raster bytes using magic signatures.
#[must_use]
pub fn detect_mime_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\xFF\xD8\xFF") {
        "image/jpeg"
    } else if bytes.starts_with(b"\x89PNG\r\n\x1A\n") {
        "image/png"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.len() >= 12
        && &bytes[4..8] == b"ftyp"
        && (&bytes[8..12] == b"avif" || &bytes[8..12] == b"avis")
    {
        "image/avif"
    } else if bytes.starts_with(b"BM") {
        "image/bmp"
    } else {
        "application/octet-stream"
    }
}

fn encode_image(
    image: &Image,
    origin_format: Option<Format>,
    params: &Params,
) -> Result<EncodedImage, GlideError> {
    let format = resolve_format(params.get("fm").map(String::as_str), origin_format)?;
    let quality = resolve_quality(params.get("q").map(String::as_str));
    let encoded = match format {
        Format::Jpeg | Format::Webp | Format::Avif => image.encode(format, Some(quality.max(1)))?,
        Format::Png | Format::Gif | Format::Bmp => image.encode(format, None)?,
        _ => image.encode(format, Some(quality.max(1)))?,
    };
    Ok(encoded)
}

// 1. Orientation (`or`)
fn apply_orientation(image: &mut Image, params: &Params) -> Result<(), GlideError> {
    let or = params.get("or").map(String::as_str).unwrap_or("auto");
    match or {
        // Intervention Image v4 rotates clockwise; `laravel-rust-image-core::Image::rotate` rotates CCW.
        "90" => {
            image.rotate(270.0, ImageColor::TRANSPARENT)?;
        }
        "180" => {
            image.rotate(180.0, ImageColor::TRANSPARENT)?;
        }
        "270" => {
            image.rotate(90.0, ImageColor::TRANSPARENT)?;
        }
        // `0`, `auto`, or invalid (falls back to `auto`, already applied during decode).
        _ => {}
    }
    Ok(())
}

// 2. Crop (`crop=w,h,x,y`)
fn apply_crop(image: &mut Image, params: &Params) -> Result<(), GlideError> {
    let Some(raw) = params.get("crop") else {
        return Ok(());
    };
    if raw.is_empty() {
        return Ok(());
    }
    let parts: Vec<&str> = raw.split(',').collect();
    if parts.len() != 4 {
        return Ok(());
    }
    let Some(w_f) = parse_php_numeric(parts[0]) else {
        return Ok(());
    };
    let Some(h_f) = parse_php_numeric(parts[1]) else {
        return Ok(());
    };
    let Some(x_f) = parse_php_numeric(parts[2]) else {
        return Ok(());
    };
    let Some(y_f) = parse_php_numeric(parts[3]) else {
        return Ok(());
    };
    if w_f <= 0.0 || h_f <= 0.0 || x_f < 0.0 || y_f < 0.0 {
        return Ok(());
    }
    let x = x_f as u64;
    let y = y_f as u64;
    let img_w = u64::from(image.width());
    let img_h = u64::from(image.height());
    if x >= img_w || y >= img_h {
        return Ok(());
    }
    let cw = (w_f as u64).min(img_w - x) as u32;
    let ch = (h_f as u64).min(img_h - y) as u32;
    if cw == 0 || ch == 0 {
        return Ok(());
    }
    image.crop(
        cw,
        ch,
        (x as i32, y as i32),
        ImageColor::TRANSPARENT,
        Alignment::TopLeft,
    )?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum FitMode {
    Contain,
    Max,
    Fill,
    FillMax,
    Stretch,
    Cover(Alignment),
    CropFocal { x_pct: u32, y_pct: u32, zoom: f64 },
}

fn parse_fit_mode(raw: Option<&str>) -> FitMode {
    let Some(fit) = raw else {
        return FitMode::Contain;
    };
    match fit {
        "contain" => FitMode::Contain,
        "max" => FitMode::Max,
        "fill" => FitMode::Fill,
        "fill-max" => FitMode::FillMax,
        "stretch" => FitMode::Stretch,
        "cover" | "crop" | "cover-center" | "crop-center" => FitMode::Cover(Alignment::Center),
        "cover-top-left" | "crop-top-left" => FitMode::Cover(Alignment::TopLeft),
        "cover-top" | "crop-top" => FitMode::Cover(Alignment::Top),
        "cover-top-right" | "crop-top-right" => FitMode::Cover(Alignment::TopRight),
        "cover-left" | "crop-left" => FitMode::Cover(Alignment::Left),
        "cover-right" | "crop-right" => FitMode::Cover(Alignment::Right),
        "cover-bottom-left" | "crop-bottom-left" => FitMode::Cover(Alignment::BottomLeft),
        "cover-bottom" | "crop-bottom" => FitMode::Cover(Alignment::Bottom),
        "cover-bottom-right" | "crop-bottom-right" => FitMode::Cover(Alignment::BottomRight),
        other => {
            if let Some(focal) = parse_focal_crop(other) {
                focal
            } else {
                FitMode::Contain
            }
        }
    }
}

fn parse_focal_crop(fit: &str) -> Option<FitMode> {
    let rest = fit.strip_prefix("crop-")?;
    let parts: Vec<&str> = rest.split('-').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return None;
    }
    if parts[0].is_empty() || parts[0].len() > 3 || !parts[0].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if parts[1].is_empty() || parts[1].len() > 3 || !parts[1].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let x_pct: u32 = parts[0].parse().ok()?;
    let y_pct: u32 = parts[1].parse().ok()?;
    let zoom: f64 = if let Some(z_str) = parts.get(2) {
        if !is_valid_focal_zoom(z_str) {
            return None;
        }
        z_str.parse().ok()?
    } else {
        1.0
    };
    if x_pct > 100 || y_pct > 100 || zoom > 100.0 {
        return Some(FitMode::CropFocal {
            x_pct: 50,
            y_pct: 50,
            zoom: 1.0,
        });
    }
    Some(FitMode::CropFocal { x_pct, y_pct, zoom })
}

fn is_valid_focal_zoom(s: &str) -> bool {
    let mut parts = s.split('.');
    let Some(int_part) = parts.next() else {
        return false;
    };
    if int_part.is_empty() || int_part.len() > 3 || !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(frac) => parts.next().is_none() && !frac.is_empty() && frac.bytes().all(|b| b.is_ascii_digit()),
    }
}

fn parse_positive_dim(raw: Option<&str>) -> Option<u32> {
    let raw = raw?;
    // Match PHP `(int) $val` semantics for numeric prefixes, accepting positive integers/floats.
    let val = parse_php_numeric(raw)?;
    if val <= 0.0 || !val.is_finite() {
        return None;
    }
    let trunc = val as u64;
    if trunc == 0 {
        return None;
    }
    u32::try_from(trunc).ok()
}

fn resolve_missing_dimensions(img_w: u32, img_h: u32, w: Option<u32>, h: Option<u32>) -> (u32, u32) {
    match (w, h) {
        (Some(w), Some(h)) => (w, h),
        (None, None) => (img_w, img_h),
        (Some(w), None) => {
            let scaled_h = (f64::from(w) * f64::from(img_h) / f64::from(img_w))
                .round()
                .max(1.0) as u32;
            (w, scaled_h)
        }
        (None, Some(h)) => {
            let scaled_w = (f64::from(h) * f64::from(img_w) / f64::from(img_h))
                .round()
                .max(1.0) as u32;
            (scaled_w, h)
        }
    }
}

// 3. Size (`w`, `h`, `fit`, `dpr`, `max_image_size`)
fn apply_size(image: &mut Image, params: &Params, limits: &SecurityLimits) -> Result<(), GlideError> {
    let req_w = parse_positive_dim(params.get("w").map(String::as_str));
    let req_h = parse_positive_dim(params.get("h").map(String::as_str));
    let fit = parse_fit_mode(params.get("fit").map(String::as_str));
    let dpr = parse_effective_dpr(params.get("dpr").map(String::as_str), limits.max_dpr);

    let (w, h) = resolve_missing_dimensions(image.width(), image.height(), req_w, req_h);
    let mut w = (f64::from(w) * dpr).round().max(1.0) as u32;
    let mut h = (f64::from(h) * dpr).round().max(1.0) as u32;

    if let Some(max_size) = limits.max_image_size {
        let area = u64::from(w) * u64::from(h);
        if area > max_size && max_size > 0 {
            let factor = (area as f64 / max_size as f64).sqrt();
            w = ((f64::from(w) / factor) as u32).max(1);
            h = ((f64::from(h) / factor) as u32).max(1);
        }
    }

    limits.check_dimensions(w, h)?;

    let has_zoom = matches!(fit, FitMode::CropFocal { zoom, .. } if (zoom - 1.0).abs() > f64::EPSILON);
    if w == image.width() && h == image.height() && !has_zoom {
        return Ok(());
    }

    run_resize(image, fit, w, h, limits)
}

fn run_resize(
    image: &mut Image,
    fit: FitMode,
    w: u32,
    h: u32,
    limits: &SecurityLimits,
) -> Result<(), GlideError> {
    match fit {
        FitMode::Contain => {
            image.scale(Some(w), Some(h))?;
        }
        FitMode::Max => {
            image.scale_down(Some(w), Some(h))?;
        }
        FitMode::Fill => {
            image.pad(w, h, ImageColor::rgba(255, 255, 255, 0), Alignment::Center)?;
        }
        FitMode::FillMax => {
            image.contain(w, h, ImageColor::rgba(255, 255, 255, 0), Alignment::Center)?;
        }
        FitMode::Stretch => {
            image.resize(Some(w), Some(h))?;
        }
        FitMode::Cover(anchor) => {
            image.cover(w, h, anchor)?;
        }
        FitMode::CropFocal { x_pct, y_pct, zoom } => {
            if zoom > limits.max_zoom {
                return Err(GlideError::LimitExceeded(format!(
                    "focal crop zoom {zoom} exceeds maximum {}",
                    limits.max_zoom
                )));
            }
            let effective_zoom = zoom.max(1.0);
            let iw = f64::from(image.width());
            let ih = f64::from(image.height());
            let (rw, rh) = if f64::from(h) > f64::from(w) * (ih / iw) {
                (f64::from(h) * (iw / ih), f64::from(h))
            } else {
                (f64::from(w), f64::from(w) * (ih / iw))
            };
            let sw = (rw * effective_zoom).ceil().max(f64::from(w)) as u32;
            let sh = (rh * effective_zoom).ceil().max(f64::from(h)) as u32;
            limits.check_dimensions(sw, sh)?;
            image.scale(Some(sw), Some(sh))?;

            let max_ox = image.width().saturating_sub(w) as i64;
            let max_oy = image.height().saturating_sub(h) as i64;
            let raw_ox =
                ((f64::from(image.width()) * f64::from(x_pct) / 100.0) - (f64::from(w) / 2.0)) as i64;
            let raw_oy =
                ((f64::from(image.height()) * f64::from(y_pct) / 100.0) - (f64::from(h) / 2.0)) as i64;
            let ox = raw_ox.clamp(0, max_ox) as i32;
            let oy = raw_oy.clamp(0, max_oy) as i32;
            image.crop(w, h, (ox, oy), ImageColor::TRANSPARENT, Alignment::TopLeft)?;
        }
    }
    Ok(())
}

// 4. Brightness (`bri` in -100..=100)
fn apply_brightness(image: &mut Image, params: &Params) {
    if let Some(level) = parse_signed_range(params.get("bri").map(String::as_str), -100, 100) {
        image.brightness(level);
    }
}

// 5. Contrast (`con` in -100..=100)
fn apply_contrast(image: &mut Image, params: &Params) {
    if let Some(level) = parse_signed_range(params.get("con").map(String::as_str), -100, 100) {
        image.contrast(level);
    }
}

fn parse_signed_range(raw: Option<&str>, min: i32, max: i32) -> Option<i32> {
    let raw = raw?;
    if raw.is_empty() {
        return None;
    }
    // Matches PHP regex `/^-*[0-9]+$/`.
    let trimmed = raw.trim_start_matches('-');
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Single optional minus sign for valid signed integer.
    if raw.starts_with("--") {
        return None;
    }
    let val: i32 = raw.parse().ok()?;
    (min..=max).contains(&val).then_some(val)
}

// 6 & 7. Gamma (`gam` in 0.1..=9.99) and Sharpen (`sharp` in 0..=100)
fn parse_gamma_lut(params: &Params) -> Option<[u8; 256]> {
    let raw = params.get("gam")?;
    if raw.is_empty() {
        return None;
    }
    let bytes = raw.as_bytes();
    if !bytes[0].is_ascii_digit() {
        return None;
    }
    let rest = raw[1..].trim_start_matches('.');
    if !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let gamma = raw.parse::<f64>().ok()?;
    if !(0.1..=9.99).contains(&gamma) || (gamma - 1.0).abs() < f64::EPSILON {
        return None;
    }
    let inv = 1.0 / gamma;
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        *slot = ((f64::from(i as u8) / 255.0).powf(inv) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    Some(lut)
}

fn parse_sharpen_kernel(params: &Params) -> Option<[[f64; 3]; 3]> {
    let raw = params.get("sharp")?;
    let val = parse_php_numeric(raw)?;
    if !(0.0..=100.0).contains(&val) {
        return None;
    }
    let level = val as u32;
    if level == 0 {
        return None;
    }
    // Matches Intervention Image GD SharpenModifier 3x3 convolution kernel.
    let min = if level >= 10 {
        f64::from(level) * -0.01
    } else {
        0.0
    };
    let max = f64::from(level) * -0.025;
    let center = -(4.0 * min + 4.0 * max) + 1.0;
    Some([[min, max, min], [max, center, max], [min, max, min]])
}

fn apply_gamma_and_sharpen(
    image: &mut Image,
    params: &Params,
    manager: &ImageManager,
    preserve_animation: bool,
) -> Result<(), GlideError> {
    let gamma_lut = parse_gamma_lut(params);
    let sharpen_kernel = parse_sharpen_kernel(params);
    if gamma_lut.is_none() && sharpen_kernel.is_none() {
        return Ok(());
    }

    transform_rgba_lossless(image, manager, preserve_animation, |buf| {
        if let Some(ref lut) = gamma_lut {
            for pixel in buf.pixels_mut() {
                pixel.0[0] = lut[usize::from(pixel.0[0])];
                pixel.0[1] = lut[usize::from(pixel.0[1])];
                pixel.0[2] = lut[usize::from(pixel.0[2])];
            }
        }
        if let Some(ref kernel) = sharpen_kernel {
            let (w, h) = buf.dimensions();
            let src = buf.clone();
            for y in 0..h {
                for x in 0..w {
                    let mut acc = [0.0_f64; 3];
                    for (ky, row) in kernel.iter().enumerate() {
                        let sy = (i64::from(y) + ky as i64 - 1).clamp(0, i64::from(h - 1)) as u32;
                        for (kx, &weight) in row.iter().enumerate() {
                            let sx = (i64::from(x) + kx as i64 - 1).clamp(0, i64::from(w - 1)) as u32;
                            let p = src.get_pixel(sx, sy).0;
                            acc[0] += f64::from(p[0]) * weight;
                            acc[1] += f64::from(p[1]) * weight;
                            acc[2] += f64::from(p[2]) * weight;
                        }
                    }
                    let a = src.get_pixel(x, y).0[3];
                    buf.put_pixel(
                        x,
                        y,
                        Rgba([
                            acc[0].round().clamp(0.0, 255.0) as u8,
                            acc[1].round().clamp(0.0, 255.0) as u8,
                            acc[2].round().clamp(0.0, 255.0) as u8,
                            a,
                        ]),
                    );
                }
            }
        }
    })
}

// 8. Filter (`filt`: `greyscale` | `sepia`)
fn apply_filter(image: &mut Image, params: &Params) {
    match params.get("filt").map(String::as_str) {
        Some("greyscale") => {
            image.greyscale();
        }
        Some("sepia") => {
            image
                .greyscale()
                .brightness(-10)
                .contrast(10)
                .colorize(38, 27, 12)
                .brightness(-10)
                .contrast(10);
        }
        _ => {}
    }
}

// 9. Flip (`flip`: `h` | `v` | `both`)
fn apply_flip(image: &mut Image, params: &Params) {
    match params.get("flip").map(String::as_str) {
        Some("h") => {
            image.flop();
        }
        Some("v") => {
            image.flip();
        }
        Some("both") => {
            image.flop().flip();
        }
        _ => {}
    }
}

// 10. Blur (`blur` in 0..=100, capped by SecurityLimits::max_blur)
fn apply_blur(image: &mut Image, params: &Params, limits: &SecurityLimits) {
    let Some(raw) = params.get("blur") else {
        return;
    };
    let Some(val) = parse_php_numeric(raw) else {
        return;
    };
    if !(0.0..=100.0).contains(&val) {
        return;
    }
    let passes = (val as u32).min(limits.max_blur);
    if passes > 0 {
        image.blur(passes);
    }
}

// 11. Pixelate (`pixel` in 0..=1000)
fn apply_pixelate(
    image: &mut Image,
    params: &Params,
    manager: &ImageManager,
    preserve_animation: bool,
) -> Result<(), GlideError> {
    let Some(raw) = params.get("pixel") else {
        return Ok(());
    };
    let Some(val) = parse_php_numeric(raw) else {
        return Ok(());
    };
    if !(0.0..=1000.0).contains(&val) {
        return Ok(());
    }
    let block = val as u32;
    if block <= 1 {
        return Ok(());
    }

    transform_rgba_lossless(image, manager, preserve_animation, |buf| {
        let (w, h) = buf.dimensions();
        let mut by = 0;
        while by < h {
            let y_end = (by + block).min(h);
            let mut bx = 0;
            while bx < w {
                let x_end = (bx + block).min(w);
                let mut sum = [0u64; 4];
                let mut count = 0u64;
                for y in by..y_end {
                    for x in bx..x_end {
                        let p = buf.get_pixel(x, y).0;
                        for (s, &c) in sum.iter_mut().zip(&p) {
                            *s += u64::from(c);
                        }
                        count += 1;
                    }
                }
                if let Some(avg_r) = (sum[0] + count / 2).checked_div(count) {
                    let avg = Rgba([
                        avg_r as u8,
                        (sum[1] + count / 2).checked_div(count).unwrap_or(0) as u8,
                        (sum[2] + count / 2).checked_div(count).unwrap_or(0) as u8,
                        (sum[3] + count / 2).checked_div(count).unwrap_or(0) as u8,
                    ]);
                    for y in by..y_end {
                        for x in bx..x_end {
                            buf.put_pixel(x, y, avg);
                        }
                    }
                }
                bx += block;
            }
            by += block;
        }
    })
}

// 12. Watermark (`mark*`)
fn apply_watermark<W: Storage>(
    image: &mut Image,
    params: &Params,
    watermarks: &W,
    watermarks_path_prefix: &str,
    limits: &SecurityLimits,
) -> Result<(), GlideError> {
    let Some(raw_mark) = params.get("mark") else {
        return Ok(());
    };
    if raw_mark.is_empty() {
        return Ok(());
    }

    let wm_path = resolve_watermark_path(raw_mark, watermarks_path_prefix)?;
    if !watermarks.exists(&wm_path)? {
        return Ok(());
    }

    let wm_bytes = watermarks.read_bounded(&wm_path, limits.max_watermark_bytes)?;
    pre_check_watermark_header(&wm_bytes, limits)?;
    let wm_manager = ImageManager::new(limits.watermark_image_options());
    let mut watermark = wm_manager.read(&wm_bytes)?;
    limits.check_watermark_dimensions(watermark.width(), watermark.height())?;

    let dpr = parse_effective_dpr(params.get("dpr").map(String::as_str), limits.max_dpr);
    let dim = Dimension::new(image.width(), image.height(), dpr);

    let markw = params.get("markw").and_then(|v| dim.get(v));
    let markh = params.get("markh").and_then(|v| dim.get(v));
    let mut markx = params.get("markx").and_then(|v| dim.get(v)).unwrap_or(0.0);
    let mut marky = params.get("marky").and_then(|v| dim.get(v)).unwrap_or(0.0);
    if let Some(pad) = params.get("markpad").and_then(|v| dim.get(v)) {
        markx = pad;
        marky = pad;
    }

    let markfit = parse_watermark_fit(params.get("markfit").map(String::as_str));
    let markpos = parse_watermark_position(params.get("markpos").map(String::as_str));
    let markalpha = parse_watermark_alpha(params.get("markalpha").map(String::as_str));

    // Resize watermark with Glide's Size rules, constrained by watermark limits.
    let target_w = markw
        .and_then(|v| (v as u64).try_into().ok())
        .filter(|&n: &u32| n > 0);
    let target_h = markh
        .and_then(|v| (v as u64).try_into().ok())
        .filter(|&n: &u32| n > 0);
    if target_w.is_some() || target_h.is_some() {
        let (rw, rh) = resolve_missing_dimensions(watermark.width(), watermark.height(), target_w, target_h);
        limits.check_watermark_dimensions(rw, rh)?;
        let wm_limits = SecurityLimits {
            max_width: limits.max_watermark_dimension,
            max_height: limits.max_watermark_dimension,
            max_pixels: limits.max_watermark_pixels,
            max_image_size: None,
            ..limits.clone()
        };
        run_resize(&mut watermark, markfit, rw, rh, &wm_limits)?;
    }

    image.place(&watermark, markpos, (markx as i32, marky as i32), markalpha);
    Ok(())
}

fn parse_watermark_fit(raw: Option<&str>) -> FitMode {
    match raw {
        Some("contain") | None => FitMode::Contain,
        Some("max") => FitMode::Max,
        Some("stretch") => FitMode::Stretch,
        Some("crop") | Some("crop-center") => FitMode::Cover(Alignment::Center),
        Some("crop-top-left") => FitMode::Cover(Alignment::TopLeft),
        Some("crop-top") => FitMode::Cover(Alignment::Top),
        Some("crop-top-right") => FitMode::Cover(Alignment::TopRight),
        Some("crop-left") => FitMode::Cover(Alignment::Left),
        Some("crop-right") => FitMode::Cover(Alignment::Right),
        Some("crop-bottom-left") => FitMode::Cover(Alignment::BottomLeft),
        Some("crop-bottom") => FitMode::Cover(Alignment::Bottom),
        Some("crop-bottom-right") => FitMode::Cover(Alignment::BottomRight),
        _ => FitMode::Contain,
    }
}

fn parse_watermark_position(raw: Option<&str>) -> Alignment {
    match raw {
        Some("top-left") => Alignment::TopLeft,
        Some("top") => Alignment::Top,
        Some("top-right") => Alignment::TopRight,
        Some("left") => Alignment::Left,
        Some("center") => Alignment::Center,
        Some("right") => Alignment::Right,
        Some("bottom-left") => Alignment::BottomLeft,
        Some("bottom") => Alignment::Bottom,
        _ => Alignment::BottomRight,
    }
}

fn parse_watermark_alpha(raw: Option<&str>) -> u8 {
    let Some(raw) = raw else {
        return 100;
    };
    let Some(val) = parse_php_numeric(raw) else {
        return 100;
    };
    if !(0.0..=100.0).contains(&val) {
        return 100;
    }
    val as u8
}

// 13. Background (`bg`)
fn apply_background(image: &mut Image, params: &Params, manager: &ImageManager) -> Result<(), GlideError> {
    let Some(bg) = params.get("bg") else {
        return Ok(());
    };
    if bg.is_empty() {
        return Ok(());
    }
    let color = GlideColor::parse(bg).to_image_color();
    let mut canvas = manager.create(image.width(), image.height())?;
    canvas.fill(color);
    canvas.place(image, Alignment::TopLeft, (0, 0), 100);
    *image = canvas;
    Ok(())
}

// 14. Border (`border=<width>,<color>,<method>`)
fn apply_border(
    image: &mut Image,
    params: &Params,
    manager: &ImageManager,
    limits: &SecurityLimits,
) -> Result<(), GlideError> {
    let Some(raw) = params.get("border") else {
        return Ok(());
    };
    if raw.is_empty() {
        return Ok(());
    }
    let parts: Vec<&str> = raw.split(',').collect();
    let dpr = parse_effective_dpr(params.get("dpr").map(String::as_str), limits.max_dpr);
    let Some(width_f) = Dimension::new(image.width(), image.height(), dpr).get(parts[0]) else {
        return Ok(());
    };
    if width_f > f64::from(limits.max_border_width) {
        return Err(GlideError::LimitExceeded(format!(
            "border width {width_f} exceeds maximum {}",
            limits.max_border_width
        )));
    }
    let color = GlideColor::parse(parts.get(1).copied().unwrap_or("ffffff")).to_image_color();
    let method = parts.get(2).copied().unwrap_or("overlay");

    match method {
        "expand" => {
            let delta = (width_f * 2.0).round() as u32;
            let new_w = image.width().saturating_add(delta);
            let new_h = image.height().saturating_add(delta);
            limits.check_dimensions(new_w, new_h)?;
            let mut canvas = manager.create(new_w, new_h)?;
            canvas.fill(color);
            canvas.place(image, Alignment::Center, (0, 0), 100);
            *image = canvas;
        }
        "shrink" => {
            let delta = (width_f * 2.0).round() as u32;
            let orig_w = image.width();
            let orig_h = image.height();
            let inner_w = orig_w.saturating_sub(delta);
            let inner_h = orig_h.saturating_sub(delta);
            let mut canvas = manager.create(orig_w, orig_h)?;
            canvas.fill(color);
            if inner_w > 0 && inner_h > 0 {
                image.resize(Some(inner_w), Some(inner_h))?;
                canvas.place(image, Alignment::Center, (0, 0), 100);
            }
            *image = canvas;
        }
        // `overlay` (default)
        _ => {
            let bw = (width_f as u32).min(image.width()).min(image.height());
            if bw == 0 {
                return Ok(());
            }
            let (w, h) = image.dimensions();
            if bw * 2 >= w || bw * 2 >= h {
                let mut cover = manager.create(w, h)?;
                cover.fill(color);
                image.place(&cover, Alignment::TopLeft, (0, 0), 100);
            } else {
                // Draw four non-overlapping strips so semi-transparent borders never double-blend corners.
                let mut h_strip = manager.create(w, bw)?;
                h_strip.fill(color);
                image.place(&h_strip, Alignment::TopLeft, (0, 0), 100);
                image.place(&h_strip, Alignment::BottomLeft, (0, 0), 100);

                let mid_h = h - bw * 2;
                if mid_h > 0 {
                    let mut v_strip = manager.create(bw, mid_h)?;
                    v_strip.fill(color);
                    image.place(&v_strip, Alignment::TopLeft, (0, bw as i32), 100);
                    image.place(&v_strip, Alignment::TopRight, (0, bw as i32), 100);
                }
            }
        }
    }
    Ok(())
}

// Lossless RGBA8 buffer round-trip through `laravel-rust-image-core` for pixel-level filters
// (`Gamma`, `Sharpen`, `Pixelate`) not yet exposed directly on `laravel_rust_image_core::Image`.
// Preserves all frames, delays, and loop counts when `preserve_animation` is true (animated GIF
// output), while keeping lossless 32-bit RGBA PNG round-trips for single-frame outputs so partial
// alpha and full 24-bit color are never quantized.
fn transform_rgba_lossless(
    image: &mut Image,
    manager: &ImageManager,
    preserve_animation: bool,
    mut transform: impl FnMut(&mut RgbaImage),
) -> Result<(), GlideError> {
    if preserve_animation && image.is_animated() {
        let encoded_gif = image.encode(Format::Gif, None)?;
        let decoder = GifDecoder::new(Cursor::new(encoded_gif.to_bytes()))
            .map_err(laravel_rust_image_core::Error::from)?;
        let loops = decoder.loop_count();
        let frames = decoder
            .into_frames()
            .collect_frames()
            .map_err(laravel_rust_image_core::Error::from)?;

        let mut out_bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut out_bytes);
            let repeat = match loops {
                LoopCount::Infinite => Repeat::Infinite,
                LoopCount::Finite(n) => Repeat::Finite(u16::try_from(n.get()).unwrap_or(u16::MAX)),
            };
            encoder
                .set_repeat(repeat)
                .map_err(laravel_rust_image_core::Error::from)?;

            for frame in frames {
                let left = frame.left();
                let top = frame.top();
                let delay = frame.delay();
                let mut buf = frame.into_buffer();
                transform(&mut buf);
                encoder
                    .encode_frame(Frame::from_parts(buf, left, top, delay))
                    .map_err(laravel_rust_image_core::Error::from)?;
            }
        }

        let mut reload_opts = manager.options().clone();
        reload_opts.auto_orientation = false;
        reload_opts.decode_animation = true;
        reload_opts.max_input_bytes = out_bytes.len().max(reload_opts.max_input_bytes);
        *image = ImageManager::new(reload_opts).read(&out_bytes)?;
        return Ok(());
    }

    let (w, h) = image.dimensions();
    let mut buf = RgbaImage::from_fn(w, h, |x, y| {
        let ch = image.pick_color(x, y).map_or([0, 0, 0, 0], ImageColor::channels);
        Rgba(ch)
    });
    transform(&mut buf);

    let mut png_bytes = Vec::new();
    let encoder = PngEncoder::new(Cursor::new(&mut png_bytes));
    encoder
        .write_image(buf.as_raw(), w, h, ExtendedColorType::Rgba8)
        .map_err(laravel_rust_image_core::Error::from)?;
    // Reload through a fresh manager with auto_orientation disabled (already oriented).
    let mut reload_opts = manager.options().clone();
    reload_opts.auto_orientation = false;
    reload_opts.max_input_bytes = png_bytes.len().max(reload_opts.max_input_bytes);
    *image = ImageManager::new(reload_opts).read(&png_bytes)?;
    Ok(())
}

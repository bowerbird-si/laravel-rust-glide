//! Typed errors returned by `laravel-rust-glide-core`.

use thiserror::Error;

/// Failures produced during Glide URL signing, path resolution, manipulation, or storage I/O.
///
/// Corresponds to PHP `League\Glide\Signatures\SignatureException`,
/// `League\Glide\Filesystem\FileNotFoundException`,
/// `League\Glide\Filesystem\FilesystemException`, and `\InvalidArgumentException`.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum GlideError {
    /// A request signature parameter (`s`) was not provided (`SignatureException`).
    #[error("Signature is missing.")]
    MissingSignature,

    /// A request signature parameter (`s`) did not match (`SignatureException`).
    #[error("Signature is not valid.")]
    InvalidSignature,

    /// No image path remained after trimming slashes and stripping `base_url` (`FileNotFoundException`).
    #[error("Image path missing.")]
    MissingPath,

    /// A source, cache, or watermark path failed containment or normalization checks.
    #[error("invalid path: {0}")]
    InvalidPath(String),

    /// A base URL could not be parsed (`UrlBuilder::getUrl` `\InvalidArgumentException`).
    #[error("Not a valid path.")]
    InvalidBaseUrl,

    /// The source image could not be found (`FileNotFoundException`).
    #[error("Could not find the image `{0}`.")]
    FileNotFound(String),

    /// Reading from or writing to a storage backend failed (`FilesystemException`).
    #[error("{0}")]
    Filesystem(String),

    /// An unknown output format was requested in `fm` (`Encoder::getFormat`).
    #[error("Invalid format provided: {0}")]
    InvalidFormat(String),

    /// A known Glide format is not supported by the Rust raster codec (`tiff`, `heic`, `jxl`, or `avif` without the `avif` feature).
    #[error("Unsupported format: {0}")]
    UnsupportedFormat(String),

    /// A configured security or resource cap was exceeded (dimensions, pixels, input size, zoom, blur, or parameter count).
    #[error("limit exceeded: {0}")]
    LimitExceeded(String),

    /// Cache deletion was requested while `group_cache_in_folders` is disabled.
    #[error(
        "Deleting cached image manipulations is not possible when grouping cache into folders is disabled."
    )]
    CacheDeletionUnsupported,

    /// An invalid configuration value was supplied (for example, an empty signing key).
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    /// Underlying image decoding, transformation, or encoding failure from `laravel-rust-image-core`.
    #[error(transparent)]
    Image(#[from] laravel_rust_image_core::Error),
}

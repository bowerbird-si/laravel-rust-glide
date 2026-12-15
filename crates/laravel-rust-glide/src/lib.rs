//! Rust port of league/glide: on-the-fly HTTP image manipulation server with signed URLs and disk caching.
//!
//! Upstream: <https://github.com/thephpleague/glide>
//!
//! ```
//! assert_eq!(laravel_rust_glide::version(), env!("CARGO_PKG_VERSION"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// The version of this crate.
///
/// ```
/// assert!(!laravel_rust_glide::version().is_empty());
/// ```
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
    }
}

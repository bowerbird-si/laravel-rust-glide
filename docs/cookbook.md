# Cookbook

End-to-end recipes for responsive image URLs, watermarked assets on a dedicated disk, cache invalidation on upload replacement, and framework-free pipelines.

## Responsive image srcset with signed presets

### Goal

Generate a signed `srcset` for multiple widths and formats using shared presets without exposing unsigned resize parameters.

### Setup

Register presets in your application's `GlideConfig` and resolve `GlideUrl` from the container.

### Complete code

```rust
use laravel_rust_glide::{GlideConfig, GlideError, GlideUrl, params_from};

pub fn build_responsive_srcset(
    config: &GlideConfig,
    image_path: &str,
) -> Result<String, GlideError> {
    let helper = GlideUrl::from_config(config)?;
    let widths = ["400", "800", "1200"];
    let mut entries = Vec::with_capacity(widths.len());
    for width in widths {
        let url = helper.url(
            image_path,
            &params_from([("w", width), ("fm", "webp"), ("q", "82")]),
        )?;
        entries.push(format!("{url} {width}w"));
    }
    Ok(entries.join(", "))
}
```

### How it works and pitfalls

Each candidate URL signs its full path and sorted query parameters with HMAC-SHA256. Because `GlideUrl` signs the exact `base_url` path prefix (such as `/img`), keep `GlideConfig::base_url` aligned with the route prefix mounted by `laravel_rust_glide::routes`.

## Watermarked gallery with a dedicated watermarks disk

### Goal

Composite a translucent brand watermark onto served gallery photos while keeping watermark files isolated from user-uploaded source images.

### Setup

Configure a separate `watermarks` disk in `Filesystems` and set `GLIDE_WATERMARKS_DISK=watermarks`.

### Complete code

```rust
use laravel_rust_glide::{GlideConfig, GlideError, GlideUrl, params_from};

pub fn watermarked_gallery_url(
    sign_key: &str,
    photo_path: &str,
) -> Result<String, GlideError> {
    let mut config = GlideConfig::default();
    config.source_disk = "gallery".to_owned();
    config.cache_disk = "glide-cache".to_owned();
    config.watermarks_disk = Some("watermarks".to_owned());
    config.sign_key = Some(sign_key.to_owned());

    let helper = GlideUrl::from_config(&config)?;
    helper.url(
        photo_path,
        &params_from([
            ("w", "1200"),
            ("mark", "brand-logo.png"),
            ("markw", "15w"),
            ("markpad", "24"),
            ("markpos", "bottom-right"),
            ("markalpha", "60"),
            ("fm", "webp"),
        ]),
    )
}
```

### How it works and pitfalls

`GlideServer` reads `mark` exclusively from `watermarks_disk` after rejecting absolute paths and traversal segments via `resolve_watermark_path`. If the watermark file is missing on that disk, Glide skips watermarking rather than failing the request.

## Invalidate cached variants when replacing a source image

### Goal

Purge every cached size and format of a source image immediately after overwriting the original file.

### Setup

Keep `group_cache_in_folders = true` (the default). Flat cache layouts cannot delete per-source variants and return `GlideError::CacheDeletionUnsupported`.

### Complete code

```rust
use laravel_rust_glide::{GlideError, GlideServer};

pub async fn purge_cached_variants(
    server: &GlideServer,
    image_path: &str,
) -> Result<(), GlideError> {
    server.delete_cache(image_path).await
}
```

### How it works and pitfalls

With `group_cache_in_folders = true`, every variant of `avatars/42.png` lives under `<cache_path_prefix>/<namespace>/avatars/42.png/<xxh3-hash>`. `delete_cache` removes only direct leaf files inside that per-source cache folder (never deleting nested subdirectories for other source paths), and returns `GlideError::CacheDeletionUnsupported` when a custom `cache_path_resolver` is configured.

## Framework-free local server with `laravel-rust-glide-core`

### Goal

Run Glide image manipulation and disk caching in a standalone Rust service or CLI without `laravel-rust`.

### Setup

Depend on `laravel-rust-glide-core` directly.

### Complete code

```rust
use std::path::Path;
use laravel_rust_glide_core::{
    GlideError, ImageResponse, ServerConfig, ServerFactory, Signature, params_from,
};

pub fn render_thumbnail(
    source_dir: &Path,
    cache_dir: &Path,
    secret: &str,
    path: &str,
) -> Result<ImageResponse, GlideError> {
    let mut config = ServerConfig::default();
    let signer = Signature::new(secret)?;
    config.signature = Some(signer.clone());

    let server = ServerFactory::create_local(source_dir, cache_dir, config)?;
    let signed = signer.add_signature(path, &params_from([("w", "320"), ("fm", "webp")]));
    server.get_image_response(path, &signed)
}
```

### How it works and pitfalls

`LocalStorage` canonicalizes its root directory and checks every path component against symlinks escaping the root. `Server::make_image` verifies the signature and pre-decode limits before opening any file.

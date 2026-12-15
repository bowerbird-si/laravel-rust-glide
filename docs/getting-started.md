# Getting started

Install laravel-rust-glide, register its service provider and route, configure your signing key and presets, and generate signed image URLs.

## Prerequisites

- Rust 1.99 or newer (edition 2024)
- A Laravel for Rust 0.3 application with configured storage disks

## Installation

Add `laravel-rust-glide` to your application:

```shellscript
cargo add --git https://github.com/bowerbird-si/laravel-rust-glide laravel-rust-glide
```

Enable the optional `avif` feature if you want AVIF encoding:

```toml
[dependencies]
laravel-rust-glide = { git = "https://github.com/bowerbird-si/laravel-rust-glide", features = ["avif"] }
```

If you want the framework-free server, manipulators, and URL signer without Laravel for Rust, depend on `laravel-rust-glide-core` directly.

## Configuration

Set a high-entropy signing key in your environment. `GlideConfig` requires a valid signature on every request by default:

```shellscript
GLIDE_SIGN_KEY="replace-with-a-long-random-secret"
GLIDE_SOURCE_DISK="local"
GLIDE_CACHE_DISK="local"
GLIDE_CACHE_PATH_PREFIX="glide-cache"
GLIDE_BASE_URL="/img"
```

### Environment variables

| Variable | Default | Purpose |
| --- | --- | --- |
| `GLIDE_SOURCE_DISK` | `local` | Laravel storage disk holding original images |
| `GLIDE_CACHE_DISK` | `local` | Laravel storage disk holding rendered cache outputs |
| `GLIDE_WATERMARKS_DISK` | unset | Dedicated disk for watermark files (`mark`) |
| `GLIDE_SOURCE_PATH_PREFIX` | `""` | Relative subdirectory prefix inside the source disk |
| `GLIDE_CACHE_PATH_PREFIX` | `glide-cache` | Relative subdirectory prefix inside the cache disk |
| `GLIDE_CACHE_NAMESPACE` | auto-derived | Explicit cache namespace (auto-derived from source/watermark disk and prefix when unset) |
| `GLIDE_WATERMARKS_PATH_PREFIX` | `""` | Relative subdirectory prefix inside the watermarks disk |
| `GLIDE_ROUTE_PREFIX` | `/img` | Route prefix used by `routes_from_config` |
| `GLIDE_BASE_URL` | `/img` | Base URL used by `GlideUrl` and stripped from request paths |
| `GLIDE_SIGN_KEY` | unset | Secret key for URL signing (required when `GLIDE_REQUIRE_SIGNATURE=true`) |
| `GLIDE_REQUIRE_SIGNATURE` | `true` | Require a valid `s` query parameter before reading any disk |
| `GLIDE_SIGNATURE_ALGORITHM` | `hmac-sha256` | `hmac-sha256` (default) or `legacy-md5` |
| `GLIDE_GROUP_CACHE_IN_FOLDERS` | `true` | Store cached variants under `<source-path>/<hash>` |
| `GLIDE_CACHE_WITH_FILE_EXTENSIONS` | `false` | Append raster output format extension to cache keys |
| `GLIDE_MAX_IMAGE_SIZE` | unset | Optional Glide proportional pixel-area downscale cap |
| `GLIDE_MAX_WIDTH` | `4096` | Hard maximum width in pixels |
| `GLIDE_MAX_HEIGHT` | `4096` | Hard maximum height in pixels |
| `GLIDE_MAX_PIXELS` | `16000000` | Hard maximum total pixel count |
| `GLIDE_MAX_INPUT_BYTES` | `33554432` | Maximum encoded source file size (32 MiB) |
| `GLIDE_MAX_OUTPUT_BYTES` | `33554432` | Maximum encoded output file size written to or read from cache (32 MiB) |
| `GLIDE_MAX_WATERMARK_BYTES` | `8388608` | Maximum encoded watermark file size (8 MiB) |
| `GLIDE_MAX_QUERY_BYTES` | `16384` | Maximum raw URL query string byte length (16 KiB) |
| `GLIDE_MAX_CONCURRENT_RENDERS` | `4` | Maximum concurrent blocking image renders per server |
| `GLIDE_MAX_DPR` | `8.0` | Maximum device pixel ratio |
| `GLIDE_MAX_ZOOM` | `10.0` | Maximum focal-crop zoom factor |
| `GLIDE_MAX_BLUR` | `32` | Maximum Gaussian blur passes |
| `GLIDE_MAX_WATERMARK_DIMENSION` | `2048` | Maximum watermark width or height |
| `GLIDE_MAX_BORDER_WIDTH` | `1024` | Maximum border width in pixels |

## Register the provider and route

Register your `GlideConfig`, add `GlideServiceProvider`, and mount `laravel_rust_glide::routes_from_config` (or `routes(route, "/img")`) in your application startup:

```rust
use laravel::Application;
use laravel::config::Env;
use laravel_rust_glide::{
    GlideConfig, GlideServiceProvider, GlideUrl, params_from, routes_from_config,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Loads GLIDE_SIGN_KEY, GLIDE_ROUTE_PREFIX, disks, and limits from the environment.
    // Fails closed if GLIDE_SIGN_KEY is unset while signing is enabled.
    let env = Env::from_iter(std::env::vars());
    let glide_config = GlideConfig::from_env(&env)?
        .with_default("fm", "webp")
        .with_preset(
            "thumb",
            params_from([("w", "200"), ("h", "200"), ("fit", "crop")]),
        );

    let url_helper = GlideUrl::from_config(&glide_config)?;
    let signed_url = url_helper.preset("avatars/cat.png", "thumb")?;
    println!("Signed Glide URL: {signed_url}");

    let route_config = glide_config.clone();
    let _builder = Application::configure()
        .with_config(move |config, _| {
            config.set(glide_config);
        })
        .with_providers(|providers| {
            providers.add(GlideServiceProvider);
        })
        .with_routing(move |routing, _| {
            routing.routes(move |route| {
                routes_from_config(route, &route_config);
            });
        });

    Ok(())
}
```

When a client requests `GET /img/avatars/cat.png?p=thumb&s=<token>`, `GlideController::show` verifies the signature in constant time, checks parameter limits, serves from the cache disk on a hit, or reads the source disk, manipulates the image on a blocking worker, caches the result, and responds with `Content-Type`, `Content-Length`, `Cache-Control`, `Expires`, `ETag`, `Last-Modified`, and `X-Content-Type-Options: nosniff`.

## Next

- Explore every manipulation parameter in [Manipulators and encoding](manipulators.md).
- See end-to-end patterns in the [Cookbook](cookbook.md).
- Review production hardening in [Security](security.md).

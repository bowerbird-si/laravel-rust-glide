//! Compile-checks and verifies every snippet shown in `docs/cookbook.md` and `docs/home.toml`.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::Path;

use laravel_rust_glide::{GlideConfig, GlideError, GlideUrl, params_from};
use laravel_rust_glide_core::{ImageResponse, ServerConfig, ServerFactory, Signature};
use laravel_rust_image_core::Image;

fn build_responsive_srcset(config: &GlideConfig, image_path: &str) -> Result<String, GlideError> {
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

fn watermarked_gallery_url(sign_key: &str, photo_path: &str) -> Result<String, GlideError> {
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

fn render_thumbnail(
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

#[test]
fn cookbook_responsive_srcset_and_watermark_urls() {
    let mut config = GlideConfig::default();
    config.sign_key = Some("cookbook-secret".to_owned());
    let srcset = build_responsive_srcset(&config, "hero.jpg").expect("srcset");
    assert!(srcset.contains("400w"));
    assert!(srcset.contains("800w"));
    assert!(srcset.contains("1200w"));
    assert!(srcset.contains("s="));

    let wm_url = watermarked_gallery_url("cookbook-secret", "gallery/1.jpg").expect("wm url");
    assert!(wm_url.contains("mark=brand-logo.png"));
    assert!(wm_url.contains("s="));
}

#[test]
fn cookbook_standalone_core_render_thumbnail() {
    let src = tempfile::tempdir().expect("src");
    let cache = tempfile::tempdir().expect("cache");
    let png = Image::create(64, 32).expect("img").to_png().expect("png");
    std::fs::write(src.path().join("banner.png"), png.to_bytes()).expect("write");

    let resp = render_thumbnail(src.path(), cache.path(), "core-secret", "banner.png").expect("render");
    assert_eq!(resp.content_type, "image/webp");
    let decoded = Image::read(&resp.bytes).expect("decode");
    assert_eq!(decoded.dimensions(), (320, 160));
}

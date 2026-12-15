//! End-to-end integration tests for the Laravel for Rust Glide adapter:
//! full HTTP routing through `GlideServiceProvider` and `GlideController::show`,
//! signed requests, disk caching, presets, watermarks, conditional 304 responses,
//! fail-closed signature rejection, traversal rejection, and pixel-bomb limits.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use laravel::Application;
use laravel::axum::body::to_bytes;
use laravel::axum::http::StatusCode;
use laravel::axum::http::header::{
    CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, EXPIRES, X_CONTENT_TYPE_OPTIONS,
};
use laravel::config::Env;
use laravel::config::filesystems::{Filesystems, LocalDisk};
use laravel::storage;
use laravel::testing::MakesHttpRequests as _;
use laravel_rust_glide::{
    GlideConfig, GlideController, GlideError, GlideServer, GlideServiceProvider, GlideUrl,
    SignatureAlgorithm, params_from, routes,
};
use laravel_rust_image_core::{Color, Image};

fn make_synthetic_png(w: u32, h: u32, color: Color) -> Vec<u8> {
    let mut img = Image::create(w, h).expect("create image");
    img.fill(color);
    img.to_png().expect("encode png").into_bytes()
}

fn build_app(
    source_dir: &std::path::Path,
    cache_dir: &std::path::Path,
    wm_dir: Option<&std::path::Path>,
    glide_cfg: GlideConfig,
) -> Application {
    let src_path = source_dir.to_path_buf();
    let cache_path = cache_dir.to_path_buf();
    let wm_path = wm_dir.map(std::path::Path::to_path_buf);

    Application::configure()
        .with_env("APP_ENV", "testing")
        .with_providers(|providers| {
            providers.add(GlideServiceProvider);
        })
        .with_config(move |config, _| {
            let mut fs = Filesystems::default();
            fs.add_disk("glide-source", LocalDisk::new(&src_path));
            fs.add_disk("glide-cache", LocalDisk::new(&cache_path));
            if let Some(ref wm) = wm_path {
                fs.add_disk("glide-watermarks", LocalDisk::new(wm));
            }
            config.set(fs);
            config.set(glide_cfg);
        })
        .with_routing(|routing, _| {
            routing.routes(|route| {
                routes(route, "/img");
            });
        })
        .create()
}

#[tokio::test]
async fn serves_signed_preset_image_through_laravel_router_and_caches_on_disk() {
    let source_dir = tempfile::tempdir().expect("source dir");
    let cache_dir = tempfile::tempdir().expect("cache dir");

    let mut cfg = GlideConfig::default();
    cfg.source_disk = "glide-source".to_owned();
    cfg.cache_disk = "glide-cache".to_owned();
    cfg.sign_key = Some("integration-secret-key".to_owned());
    cfg = cfg
        .with_default("q", "85")
        .with_preset("thumb", params_from([("w", "20"), ("h", "10"), ("fm", "png")]));

    let app = build_app(source_dir.path(), cache_dir.path(), None, cfg);
    app.boot().await.expect("boot app");

    let (signed_url, query_str) = app
        .scope(|| async {
            storage::disk("glide-source")
                .expect("source disk")
                .put(
                    "photos/banner.png",
                    make_synthetic_png(40, 20, Color::rgb(220, 40, 40)),
                )
                .await
                .expect("put source");

            let url_helper = app.resolve::<GlideUrl>().await;
            let signed = url_helper
                .preset("photos/banner.png", "thumb")
                .expect("signed url");
            let (_, q) = signed.split_once('?').expect("query");
            (signed.clone(), q.to_owned())
        })
        .await;

    // 1. Valid signed HTTP GET through the mounted Laravel route renders and caches the image.
    let res = app.get(&signed_url).await;
    res.assert_ok();
    res.assert_header("content-type", "image/png");
    res.assert_header("cache-control", "max-age=31536000, public");
    res.assert_header("x-content-type-options", "nosniff");
    let etag = res.header("etag").expect("etag header").to_owned();
    assert!(res.header("expires").is_some());
    assert!(
        res.header("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0)
            > 0
    );

    // 2. Conditional GET with matching ETag returns 304 Not Modified.
    let not_modified = app.get(&signed_url).header("if-none-match", &etag).await;
    assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(not_modified.header("etag"), Some(etag.as_str()));

    // 3. Cached bytes decode to 20x10 PNG, and delete_cache clears the cache directory.
    app.scope(|| async {
        let server = app.resolve::<GlideServer>().await;
        let mut parsed = params_from([("p", "thumb")]);
        for (k, v) in url::form_urlencoded::parse(query_str.as_bytes()) {
            parsed.insert(k.into_owned(), v.into_owned());
        }
        let img_resp = server
            .get_image_response("/img/photos/banner.png", &parsed)
            .await
            .expect("cached response");
        let decoded = Image::read(&img_resp.bytes).expect("decode output");
        assert_eq!(decoded.dimensions(), (20, 10));
        assert!(
            server
                .cache_file_exists("/img/photos/banner.png", &parsed)
                .await
                .expect("cache exists")
        );
        server
            .delete_cache("/img/photos/banner.png")
            .await
            .expect("delete cache");
        assert!(
            !server
                .cache_file_exists("/img/photos/banner.png", &parsed)
                .await
                .expect("cache deleted")
        );
    })
    .await;
}

#[tokio::test]
async fn rejects_unsigned_tampered_traversal_and_pixel_bomb_requests() {
    let source_dir = tempfile::tempdir().expect("source dir");
    let cache_dir = tempfile::tempdir().expect("cache dir");

    let mut cfg = GlideConfig::default();
    cfg.source_disk = "glide-source".to_owned();
    cfg.cache_disk = "glide-cache".to_owned();
    cfg.sign_key = Some("strict-secret-key".to_owned());

    let app = build_app(source_dir.path(), cache_dir.path(), None, cfg.clone());
    app.boot().await.expect("boot app");

    let url_helper = GlideUrl::from_config(&cfg).expect("url helper");

    app.scope(|| async {
        storage::disk("glide-source")
            .expect("source disk")
            .put("sample.png", make_synthetic_png(32, 32, Color::rgb(40, 120, 200)))
            .await
            .expect("put");
    })
    .await;

    // Missing signature -> 403 Forbidden
    let res = app.get("/img/sample.png?w=16").await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // Tampered query -> 403 Forbidden
    let signed = url_helper
        .url("sample.png", &params_from([("w", "16")]))
        .expect("url");
    let tampered = signed.replace("w=16", "w=17");
    let res = app.get(&tampered).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // Missing file with valid signature -> 404 Not Found
    let missing_url = url_helper
        .url("missing.png", &params_from([("w", "16")]))
        .expect("url");
    let res = app.get(&missing_url).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // Pixel bomb even with valid signature -> 400 Bad Request
    let bomb_url = url_helper
        .url("sample.png", &params_from([("w", "99999")]))
        .expect("url");
    let res = app.get(&bomb_url).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // Unsigned server directly still rejects traversal paths -> 400 Bad Request
    app.scope(|| async {
        let mut unsigned_cfg = GlideConfig::default();
        unsigned_cfg.source_disk = "glide-source".to_owned();
        unsigned_cfg.cache_disk = "glide-cache".to_owned();
        unsigned_cfg.require_signature = false;
        let unsigned_server = GlideServer::from_config(&unsigned_cfg).expect("unsigned server");
        let res = GlideController::serve(&unsigned_server, "/img/../secret.png", None, None).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    })
    .await;
}

#[tokio::test]
async fn watermarks_loaded_only_from_watermarks_disk() {
    let source_dir = tempfile::tempdir().expect("source dir");
    let cache_dir = tempfile::tempdir().expect("cache dir");
    let wm_dir = tempfile::tempdir().expect("wm dir");

    let mut cfg = GlideConfig::default();
    cfg.source_disk = "glide-source".to_owned();
    cfg.cache_disk = "glide-cache".to_owned();
    cfg.watermarks_disk = Some("glide-watermarks".to_owned());
    cfg.sign_key = Some("wm-secret".to_owned());

    let app = build_app(
        source_dir.path(),
        cache_dir.path(),
        Some(wm_dir.path()),
        cfg.clone(),
    );
    app.boot().await.expect("boot app");

    let url_helper = GlideUrl::from_config(&cfg).expect("url helper");

    app.scope(|| async {
        storage::disk("glide-source")
            .expect("src")
            .put("base.png", make_synthetic_png(40, 20, Color::rgb(20, 40, 200)))
            .await
            .expect("put src");
        storage::disk("glide-watermarks")
            .expect("wm")
            .put("logo.png", make_synthetic_png(10, 10, Color::rgb(220, 20, 180)))
            .await
            .expect("put wm");

        let server = app.resolve::<GlideServer>().await;
        let signed = url_helper
            .url("base.png", &params_from([("mark", "logo.png"), ("fm", "png")]))
            .expect("signed");
        let (path, query) = signed.split_once('?').expect("query");
        let res = GlideController::serve(&server, path, Some(query), None).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[CONTENT_TYPE], "image/png");
        assert_eq!(res.headers()[CACHE_CONTROL], "max-age=31536000, public");
        assert_eq!(res.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert!(res.headers().contains_key(CONTENT_LENGTH));
        assert!(res.headers().contains_key(EXPIRES));
        let bytes = to_bytes(res.into_body(), 1024 * 1024).await.expect("body");
        let img = Image::read(&bytes).expect("decode");
        let br = img.pick_color(39, 19).expect("pixel").channels();
        assert_eq!(br, [220, 20, 180, 255]);
    })
    .await;
}

#[test]
fn config_fails_closed_when_signature_required_without_key() {
    let cfg = GlideConfig::default();
    assert!(cfg.require_signature);
    assert!(matches!(cfg.validate(), Err(GlideError::InvalidConfig(_))));
    assert!(matches!(cfg.server_config(), Err(GlideError::InvalidConfig(_))));
}

#[test]
fn config_loads_env_overrides_and_redacts_debug() {
    let env = Env::from_iter([
        ("GLIDE_SOURCE_DISK", "media"),
        ("GLIDE_CACHE_DISK", "cache"),
        ("GLIDE_WATERMARKS_DISK", "watermarks"),
        ("GLIDE_SIGN_KEY", "env-super-secret"),
        ("GLIDE_SIGNATURE_ALGORITHM", "legacy-md5"),
        ("GLIDE_MAX_WIDTH", "2048"),
        ("GLIDE_MAX_BLUR", "16"),
    ]);
    let cfg = GlideConfig::from_env(&env).expect("from_env");
    assert_eq!(cfg.source_disk, "media");
    assert_eq!(cfg.cache_disk, "cache");
    assert_eq!(cfg.watermarks_disk.as_deref(), Some("watermarks"));
    assert_eq!(cfg.signature_algorithm, SignatureAlgorithm::LegacyMd5);
    assert_eq!(cfg.limits.max_width, 2048);
    assert_eq!(cfg.limits.max_blur, 16);

    let debug = format!("{cfg:?}");
    assert!(!debug.contains("env-super-secret"));
    assert!(debug.contains("[REDACTED]"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn serves_filename_with_spaces_through_laravel_router_and_coalesces_concurrent_misses() {
    let source_dir = tempfile::tempdir().expect("source dir");
    let cache_dir = tempfile::tempdir().expect("cache dir");

    let mut cfg = GlideConfig::default();
    cfg.source_disk = "glide-source".to_owned();
    cfg.cache_disk = "glide-cache".to_owned();
    cfg.sign_key = Some("space-and-concurrency-key".to_owned());
    cfg.limits.max_concurrent_renders = 2;

    let app = build_app(source_dir.path(), cache_dir.path(), None, cfg);
    app.boot().await.expect("boot app");

    let signed_url = app
        .scope(|| async {
            storage::disk("glide-source")
                .expect("source disk")
                .put(
                    "photos/summer photo.png",
                    make_synthetic_png(32, 24, Color::rgb(60, 180, 90)),
                )
                .await
                .expect("put space file");

            let url_helper = app.resolve::<GlideUrl>().await;
            let signed = url_helper
                .url(
                    "photos/summer photo.png",
                    &params_from([("w", "16"), ("fm", "png")]),
                )
                .expect("signed url");
            assert!(signed.starts_with("/img/photos/summer%20photo.png?"));
            signed
        })
        .await;

    // Relative signed URL with spaces works end-to-end through the Laravel router.
    let res = app.get(&signed_url).await;
    res.assert_ok();
    res.assert_header("content-type", "image/png");
    let etag = res.header("etag").expect("etag").to_owned();

    // Conditional revalidation hits the sidecar fast path and returns 304 Not Modified.
    let reval = app.get(&signed_url).header("if-none-match", &etag).await;
    assert_eq!(reval.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(reval.header("etag"), Some(etag.as_str()));

    // Duplicate `s` query parameter is rejected with 403 Forbidden.
    let dup_sig = format!("{signed_url}&s=0000");
    let dup_res = app.get(&dup_sig).await;
    assert_eq!(dup_res.status(), StatusCode::FORBIDDEN);

    // Concurrent cold requests for a fresh variant coalesce safely and all return the same cache key.
    app.scope(|| async {
        let server = app.resolve::<GlideServer>().await;
        let url_helper = app.resolve::<GlideUrl>().await;
        let cold_url = url_helper
            .url(
                "photos/summer photo.png",
                &params_from([("w", "12"), ("fm", "png")]),
            )
            .expect("cold url");
        let (path, query) = cold_url.split_once('?').expect("query");
        let params =
            laravel_rust_glide::parse_query_params(Some(query), &server.config().limits).expect("parse");

        let mut handles = Vec::new();
        for _ in 0..8 {
            let srv = server.clone();
            let p = path.to_owned();
            let q = params.clone();
            handles.push(laravel::task::spawn(async move { srv.make_image(&p, &q).await }));
        }

        let mut paths = Vec::new();
        for h in handles {
            paths.push(h.await.expect("join").expect("make_image"));
        }
        assert!(paths.iter().all(|p| p == &paths[0]));
    })
    .await;
}

#[tokio::test]
async fn laravel_shared_cache_auto_namespaces_distinct_source_prefixes() {
    let source_dir = tempfile::tempdir().expect("source dir");
    let cache_dir = tempfile::tempdir().expect("cache dir");

    let mut cfg_a = GlideConfig::default();
    cfg_a.source_disk = "glide-source".to_owned();
    cfg_a.cache_disk = "glide-cache".to_owned();
    cfg_a.source_path_prefix = "tenant-a".to_owned();
    cfg_a.require_signature = false;

    let mut cfg_b = GlideConfig::default();
    cfg_b.source_disk = "glide-source".to_owned();
    cfg_b.cache_disk = "glide-cache".to_owned();
    cfg_b.source_path_prefix = "tenant-b".to_owned();
    cfg_b.require_signature = false;

    let app = build_app(source_dir.path(), cache_dir.path(), None, cfg_a.clone());
    app.boot().await.expect("boot app");

    app.scope(|| async {
        let src = storage::disk("glide-source").expect("src");
        src.put(
            "tenant-a/avatar.png",
            make_synthetic_png(16, 16, Color::rgb(220, 20, 20)),
        )
        .await
        .expect("put a");
        src.put(
            "tenant-b/avatar.png",
            make_synthetic_png(16, 16, Color::rgb(20, 40, 220)),
        )
        .await
        .expect("put b");

        let server_a = GlideServer::from_config(&cfg_a).expect("server a");
        let server_b = GlideServer::from_config(&cfg_b).expect("server b");

        let params = params_from([("fm", "png")]);
        let key_a = server_a.get_cache_path("avatar.png", &params).expect("key a");
        let key_b = server_b.get_cache_path("avatar.png", &params).expect("key b");
        assert_ne!(
            key_a, key_b,
            "distinct source prefixes must not collide in shared cache"
        );

        let resp_a = server_a
            .get_image_response("avatar.png", &params)
            .await
            .expect("resp a");
        let resp_b = server_b
            .get_image_response("avatar.png", &params)
            .await
            .expect("resp b");
        let img_a = Image::read(&resp_a.bytes).expect("decode a");
        let img_b = Image::read(&resp_b.bytes).expect("decode b");
        assert_eq!(img_a.pick_color(0, 0).expect("px").channels(), [220, 20, 20, 255]);
        assert_eq!(img_b.pick_color(0, 0).expect("px").channels(), [20, 40, 220, 255]);

        // Leaf-only delete_cache("photos") never deletes nested "photos/nested.png".
        src.put(
            "tenant-a/photos/nested.png",
            make_synthetic_png(12, 12, Color::rgb(10, 200, 10)),
        )
        .await
        .expect("put nested");
        server_a
            .make_image("photos/nested.png", &params)
            .await
            .expect("cache nested");
        server_a.delete_cache("photos").await.expect("delete dir-like");
        assert!(
            server_a
                .cache_file_exists("photos/nested.png", &params)
                .await
                .expect("nested preserved")
        );
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conditional_304_enforces_current_limits_and_rejects_stale_sidecar() {
    let source_dir = tempfile::tempdir().expect("source dir");
    let cache_dir = tempfile::tempdir().expect("cache dir");

    let mut cfg = GlideConfig::default();
    cfg.source_disk = "glide-source".to_owned();
    cfg.cache_disk = "glide-cache".to_owned();
    cfg.require_signature = false;

    let app = build_app(source_dir.path(), cache_dir.path(), None, cfg.clone());
    app.boot().await.expect("boot app");

    app.scope(|| async {
        storage::disk("glide-source")
            .expect("src")
            .put(
                "sample.png",
                make_synthetic_png(32, 32, Color::rgb(100, 150, 200)),
            )
            .await
            .expect("put src");

        let server = GlideServer::from_config(&cfg).expect("server");
        let resp1 = GlideController::serve(&server, "/img/sample.png", Some("fm=png"), None).await;
        assert_eq!(resp1.status(), StatusCode::OK);
        let etag1 = resp1.headers()["etag"].to_str().expect("etag").to_owned();

        // 1. Tightened max_output_bytes rejects conditional GET instead of returning 304.
        let mut tight_cfg = cfg.clone();
        tight_cfg.limits.max_output_bytes = 16;
        let tight_server = GlideServer::from_config(&tight_cfg).expect("tight");
        let rejected =
            GlideController::serve(&tight_server, "/img/sample.png", Some("fm=png"), Some(&etag1)).await;
        assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);

        // 2. Replacing the cached body without updating the sidecar invalidates the sidecar so
        //    conditional GET falls back to 200 OK with the new ETag (never stale 304).
        let cache_key = server
            .get_cache_path("/img/sample.png", &params_from([("fm", "png")]))
            .expect("cache key");
        let replacement = make_synthetic_png(48, 48, Color::rgb(200, 40, 40));
        storage::disk("glide-cache")
            .expect("cache")
            .put(&cache_key, replacement)
            .await
            .expect("overwrite body only");

        let reval = GlideController::serve(&server, "/img/sample.png", Some("fm=png"), Some(&etag1)).await;
        assert_eq!(reval.status(), StatusCode::OK);
        let etag2 = reval.headers()["etag"].to_str().expect("etag2").to_owned();
        assert_ne!(etag1, etag2);
    })
    .await;
}

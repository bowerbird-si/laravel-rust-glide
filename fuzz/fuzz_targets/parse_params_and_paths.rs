#![no_main]

use laravel_rust_glide_core::{
    Dimension, GlideColor, Params, ServerConfig, Signature, UrlBuilder, resolve_source_path,
    resolve_watermark_path, validate_cache_path,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(input) = std::str::from_utf8(data) else {
        return;
    };

    if let Ok(resolved) = resolve_source_path(input, "img", "src") {
        assert!(!resolved.contains(".."));
        assert!(!resolved.contains('\\'));
        assert!(!resolved.contains('\0'));
        assert!(!resolved.starts_with('/'));
    }

    if let Ok(wm) = resolve_watermark_path(input, "marks") {
        assert!(!wm.contains(".."));
        assert!(!wm.contains('\\'));
        assert!(!wm.contains('\0'));
        assert!(!wm.starts_with('/'));
    }

    if let Ok(cp) = validate_cache_path(input) {
        assert!(!cp.contains(".."));
        assert!(!cp.contains('\\'));
        assert!(!cp.contains('\0'));
        assert!(!cp.starts_with('/'));
    }

    let _ = GlideColor::parse(input).formatted();
    let _ = Dimension::new(100, 100, 2.0).get(input);

    let mut params = Params::new();
    for pair in input.split('&').take(16) {
        if let Some((k, v)) = pair.split_once('=') {
            params.insert(k.to_owned(), v.to_owned());
        }
    }

    let cfg = ServerConfig::default();
    let _ = cfg.resolve_cache_path(input, &params);
    if let Ok(sig) = Signature::new("fuzz-secret") {
        let _ = sig.validate_request(input, &params);
        let builder = UrlBuilder::new("https://example.test/img", Some(sig));
        let _ = builder.get_url(input, &params);
    }
});

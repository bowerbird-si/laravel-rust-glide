#![no_main]

use std::sync::OnceLock;

use laravel_rust_glide_core::{Api, Params, SecurityLimits};
use laravel_rust_image_core::Image;
use libfuzzer_sys::fuzz_target;

fn sample_png() -> &'static [u8] {
    static PNG: OnceLock<Vec<u8>> = OnceLock::new();
    PNG.get_or_init(|| {
        Image::create(16, 12)
            .and_then(|img| img.to_png())
            .map(|enc| enc.into_bytes())
            .unwrap_or_default()
    })
}

fuzz_target!(|data: &[u8]| {
    let Ok(input) = std::str::from_utf8(data) else {
        return;
    };

    let mut params = Params::new();
    for pair in input.split('&').take(24) {
        if let Some((k, v)) = pair.split_once('=') {
            params.insert(k.to_owned(), v.to_owned());
        }
    }

    let mut limits = SecurityLimits::default();
    limits.max_width = 128;
    limits.max_height = 128;
    limits.max_pixels = 16_384;
    limits.max_blur = 4;
    limits.max_zoom = 4.0;
    limits.max_border_width = 32;

    let api = Api::new(limits);
    let _ = api.run(sample_png(), &params);
});

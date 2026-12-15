//! Quick start example compiled in CI showing signed URL generation and route registration.

use laravel::Application;
use laravel_rust_glide::{GlideConfig, GlideServiceProvider, GlideUrl, params_from, routes};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut config = GlideConfig::default();
    config.sign_key = Some("example-secret-key".to_owned());
    config = config.with_default("fm", "webp").with_preset(
        "thumb",
        params_from([("w", "200"), ("h", "200"), ("fit", "crop")]),
    );

    let url_helper = GlideUrl::from_config(&config)?;
    let signed_url = url_helper.preset("avatars/cat.png", "thumb")?;
    println!("Signed Glide URL: {signed_url}");

    let _builder = Application::configure()
        .with_providers(|providers| {
            providers.add(GlideServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.routes(|route| {
                routes(route, "/img");
            });
        });

    Ok(())
}

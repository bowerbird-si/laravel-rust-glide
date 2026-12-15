//! Quick start example compiled in CI showing signed URL generation and route registration.

use laravel::Application;
use laravel_rust_glide::{GlideConfig, GlideServiceProvider, GlideUrl, params_from, routes_from_config};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut glide_config = GlideConfig::default();
    glide_config.sign_key =
        Some(std::env::var("GLIDE_SIGN_KEY").unwrap_or_else(|_| "replace-with-env-secret".to_owned()));
    glide_config = glide_config.with_default("fm", "webp").with_preset(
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

//! Laravel for Rust service provider registering `GlideConfig`, `GlideServer`, and `GlideUrl`.

use std::sync::Arc;

use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;

use crate::config::GlideConfig;
use crate::server::GlideServer;
use crate::url::GlideUrl;

#[derive(Clone)]
struct InvalidGlideConfig(String);

/// Registers [`GlideConfig`], [`GlideServer`], and [`GlideUrl`] singletons on a Laravel for Rust application.
///
/// ```
/// use laravel::Application;
/// use laravel_rust_glide::GlideServiceProvider;
///
/// let _builder = Application::configure().with_providers(|providers| {
///     providers.add(GlideServiceProvider);
/// });
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct GlideServiceProvider;

impl ServiceProvider for GlideServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        if config.get::<GlideConfig>().is_none() {
            match GlideConfig::from_env(env) {
                Ok(section) => {
                    config.set(section);
                }
                Err(error) => {
                    config.set(InvalidGlideConfig(error.to_string()));
                }
            }
        }
    }

    fn register(&self, registrar: &mut Registrar) {
        registrar.singleton(|app: Container| async move {
            let cfg = resolve_config(&app)?;
            GlideServer::from_config(&cfg).map_err(|e| laravel::Error::msg(e.to_string()))
        });

        registrar.singleton(|app: Container| async move {
            let cfg = resolve_config(&app)?;
            GlideUrl::from_config(&cfg).map_err(|e| laravel::Error::msg(e.to_string()))
        });
    }
}

fn resolve_config(app: &Container) -> laravel::Result<GlideConfig> {
    if let Some(cfg) = app.config().get::<GlideConfig>() {
        return Ok(cfg.clone());
    }
    if let Some(InvalidGlideConfig(message)) = app.config().get::<InvalidGlideConfig>() {
        return Err(laravel::Error::msg(message.clone()));
    }
    Ok(GlideConfig::default())
}

/// Resolves the configured [`GlideServer`] singleton from the application container.
pub async fn configured_server(container: &Container) -> laravel::Result<Arc<GlideServer>> {
    container.resolve::<GlideServer>().await
}

/// Resolves the configured [`GlideUrl`] singleton from the application container.
pub async fn configured_url(container: &Container) -> laravel::Result<Arc<GlideUrl>> {
    container.resolve::<GlideUrl>().await
}

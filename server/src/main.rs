//! Scatter's self-hosted cloud sync API: accounts, workspace sync, image
//! storage, a per-user storage quota, and a logged-in devices list.
//! SQLite + files on disk under DATA_DIR - no external services needed.

mod auth;
mod config;
mod db;
mod error;
mod routes;
mod state;

use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderValue, Method, header};
use tokio::sync::Mutex;
use tower_http::cors::{AllowOrigin, Any, CorsLayer};
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;

use crate::auth::LoginLimiter;
use crate::config::Config;
use crate::state::App;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,tower_http=info".into()))
        .init();

    let config = Config::from_env();
    tokio::fs::create_dir_all(config.images_dir()).await?;
    let db = db::connect(&config.data_dir).await?;

    let cors = CorsLayer::new()
        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
        .max_age(std::time::Duration::from_secs(3600));
    let cors = match &config.cors_origins {
        Some(origins) => cors.allow_origin(AllowOrigin::list(
            origins.iter().filter_map(|o| HeaderValue::from_str(o).ok()),
        )),
        None => cors.allow_origin(Any),
    };

    // Large enough for a single workspace or image the size of the whole quota.
    let body_limit = usize::try_from(config.quota_bytes).unwrap_or(usize::MAX).saturating_add(1024 * 1024);
    let addr = format!("{}:{}", config.host, config.port);

    let state = Arc::new(App {
        db,
        config,
        quota_lock: Mutex::new(()),
        login_limiter: LoginLimiter::new(),
    });

    let app = routes::router()
        .layer(DefaultBodyLimit::max(body_limit))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state.clone());

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(
        "scatter-api listening on http://{addr} (data dir: {}, quota: {}MB, signups: {})",
        state.config.data_dir.display(),
        state.config.quota_bytes / (1024 * 1024),
        if state.config.allow_signups { "open" } else { "closed" },
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

/// Ctrl+C, or SIGTERM from systemd / docker stop.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut sig) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = term => {},
    }
    tracing::info!("shutting down");
}

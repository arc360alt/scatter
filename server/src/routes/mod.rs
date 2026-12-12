mod account;
mod devices;
mod images;
mod workspaces;

use axum::Router;
use axum::routing::{delete, get, post, put};

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/auth/signup", post(account::signup))
        .route("/auth/login", post(account::login))
        .route("/auth/logout", post(account::logout))
        .route("/auth/me", get(account::me))
        .route("/account", delete(account::delete_account))
        .route("/usage", get(account::usage))
        .route("/workspaces", get(workspaces::list))
        .route(
            "/workspaces/{client_id}",
            get(workspaces::get_one).put(workspaces::upsert).delete(workspaces::remove),
        )
        .route("/images/{image_id}", put(images::upload).get(images::download).delete(images::remove))
        .route("/devices", get(devices::list))
        .route("/devices/heartbeat", post(devices::heartbeat))
        .route("/devices/{id}/revoke", post(devices::revoke))
}

/// IDs the client generates (workspace ids, image ids, device ids) are used in
/// SQL params and, for images, file paths - so only allow a safe character set.
pub(crate) fn validate_client_id(id: &str, what: &str) -> ApiResult<()> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok { Ok(()) } else { Err(ApiError::BadRequest(format!("Invalid {what}."))) }
}

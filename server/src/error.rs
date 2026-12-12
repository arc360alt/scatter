use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// Every handler error becomes a JSON body `{ "error": "...", "code": "..." }`.
/// The client shows `error` to the user and branches on `code`.
#[derive(Debug)]
pub enum ApiError {
    BadRequest(String),
    Unauthorized(String),
    Forbidden(String),
    NotFound,
    Conflict(String),
    QuotaExceeded { cap_bytes: i64 },
    TooManyRequests(String),
    Internal(anyhow::Error),
}

pub type ApiResult<T> = Result<T, ApiError>;

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::BadRequest(m) => (StatusCode::BAD_REQUEST, "bad_request", m),
            Self::Unauthorized(m) => (StatusCode::UNAUTHORIZED, "unauthorized", m),
            Self::Forbidden(m) => (StatusCode::FORBIDDEN, "forbidden", m),
            Self::NotFound => (StatusCode::NOT_FOUND, "not_found", "Not found".into()),
            Self::Conflict(m) => (StatusCode::CONFLICT, "conflict", m),
            Self::QuotaExceeded { cap_bytes } => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "quota_exceeded",
                format!(
                    "Storage limit reached ({}MB). Delete some notes, images, or workspaces first.",
                    cap_bytes / (1024 * 1024)
                ),
            ),
            Self::TooManyRequests(m) => (StatusCode::TOO_MANY_REQUESTS, "rate_limited", m),
            Self::Internal(err) => {
                tracing::error!("internal error: {err:#}");
                (StatusCode::INTERNAL_SERVER_ERROR, "internal", "Something went wrong on the server.".into())
            }
        };
        (status, Json(json!({ "error": message, "code": code }))).into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(err: E) -> Self {
        Self::Internal(err.into())
    }
}

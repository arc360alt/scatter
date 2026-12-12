use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use super::validate_client_id;
use crate::auth::AuthUser;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

fn image_path(state: &AppState, user_id: &str, image_id: &str) -> std::path::PathBuf {
    state.config.images_dir().join(user_id).join(image_id)
}

/// Stored as sent (the client may upload SVGs or untyped blobs). Safe to serve
/// back because downloads carry `nosniff` plus a sandboxing CSP, so even an SVG
/// or HTML upload can't run script on the API's origin.
fn upload_content_type(headers: &HeaderMap) -> String {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .filter(|ct| ct.len() <= 100 && ct.contains('/') && ct.bytes().all(|b| b.is_ascii_alphanumeric() || b"/+-.".contains(&b)))
        .unwrap_or_else(|| "application/octet-stream".into())
}

pub async fn upload(
    State(state): State<AppState>,
    user: AuthUser,
    Path(image_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<StatusCode> {
    validate_client_id(&image_id, "image id")?;
    let content_type = upload_content_type(&headers);
    let size = body.len() as i64;

    let _guard = state.quota_lock.lock().await;
    let existing: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(size), 0) FROM images WHERE user_id = ? AND image_id = ?")
        .bind(&user.user_id)
        .bind(&image_id)
        .fetch_one(&state.db)
        .await?;
    let used = db::usage_bytes(&state.db, &user.user_id).await?;
    if size > existing && used - existing + size > state.config.quota_bytes {
        return Err(ApiError::QuotaExceeded { cap_bytes: state.config.quota_bytes });
    }

    // Write to a temp file then rename, so a crash mid-write never leaves a truncated image.
    let path = image_path(&state, &user.user_id, &image_id);
    tokio::fs::create_dir_all(path.parent().expect("image path has a parent")).await?;
    let tmp = path.with_extension("uploading");
    tokio::fs::write(&tmp, &body).await?;
    tokio::fs::rename(&tmp, &path).await?;

    sqlx::query(
        "INSERT INTO images (user_id, image_id, content_type, size, created_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (user_id, image_id) DO UPDATE SET content_type = excluded.content_type, size = excluded.size",
    )
    .bind(&user.user_id)
    .bind(&image_id)
    .bind(&content_type)
    .bind(size)
    .bind(db::now())
    .execute(&state.db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn download(
    State(state): State<AppState>,
    user: AuthUser,
    Path(image_id): Path<String>,
) -> ApiResult<Response> {
    validate_client_id(&image_id, "image id")?;
    let content_type: String = sqlx::query_scalar("SELECT content_type FROM images WHERE user_id = ? AND image_id = ?")
        .bind(&user.user_id)
        .bind(&image_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(ApiError::NotFound)?;
    let bytes = match tokio::fs::read(image_path(&state, &user.user_id, &image_id)).await {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(ApiError::NotFound),
        Err(e) => return Err(e.into()),
    };
    let content_type = HeaderValue::from_str(&content_type).unwrap_or(HeaderValue::from_static("application/octet-stream"));
    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
            (header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox; default-src 'none'")),
            (header::CACHE_CONTROL, HeaderValue::from_static("private, no-store")),
        ],
        bytes,
    )
        .into_response())
}

pub async fn remove(
    State(state): State<AppState>,
    user: AuthUser,
    Path(image_id): Path<String>,
) -> ApiResult<StatusCode> {
    validate_client_id(&image_id, "image id")?;
    sqlx::query("DELETE FROM images WHERE user_id = ? AND image_id = ?")
        .bind(&user.user_id)
        .bind(&image_id)
        .execute(&state.db)
        .await?;
    match tokio::fs::remove_file(image_path(&state, &user.user_id, &image_id)).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(StatusCode::NO_CONTENT)
}

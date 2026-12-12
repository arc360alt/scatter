use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::validate_client_id;
use crate::auth::{self, AuthUser};
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Deserialize)]
pub struct Credentials {
    email: String,
    password: String,
    device_id: String,
    device_label: String,
}

#[derive(Serialize)]
pub struct UserOut {
    id: String,
    email: String,
}

#[derive(Serialize)]
pub struct SessionOut {
    token: String,
    user: UserOut,
}

fn normalize_email(raw: &str) -> ApiResult<String> {
    let email = raw.trim().to_lowercase();
    let valid = email.len() <= 254
        && email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
        })
        && !email.contains(char::is_whitespace);
    if valid { Ok(email) } else { Err(ApiError::BadRequest("Enter a valid email address.".into())) }
}

fn clean_label(label: &str) -> String {
    let label: String = label.trim().chars().take(100).collect();
    if label.is_empty() { "Unknown device".into() } else { label }
}

/// Registers (or un-revokes) the device and issues a new session token bound to it.
async fn start_session(state: &AppState, user_id: &str, device_id: &str, label: &str) -> ApiResult<String> {
    let now = db::now();
    sqlx::query(
        "INSERT INTO devices (id, user_id, device_id, label, revoked_at, last_seen_at, created_at)
         VALUES (?, ?, ?, ?, NULL, ?, ?)
         ON CONFLICT (user_id, device_id)
         DO UPDATE SET label = excluded.label, revoked_at = NULL, last_seen_at = excluded.last_seen_at",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user_id)
    .bind(device_id)
    .bind(clean_label(label))
    .bind(&now)
    .bind(&now)
    .execute(&state.db)
    .await?;

    let token = auth::new_token();
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, device_id, created_at, last_used_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(auth::hash_token(&token))
    .bind(user_id)
    .bind(device_id)
    .bind(&now)
    .bind(&now)
    .execute(&state.db)
    .await?;
    Ok(token)
}

pub async fn signup(State(state): State<AppState>, Json(body): Json<Credentials>) -> ApiResult<Json<SessionOut>> {
    if !state.config.allow_signups {
        return Err(ApiError::Forbidden("Sign-ups are closed on this server.".into()));
    }
    let email = normalize_email(&body.email)?;
    validate_client_id(&body.device_id, "device id")?;
    let pw_len = body.password.chars().count();
    if pw_len < 8 {
        return Err(ApiError::BadRequest("Password must be at least 8 characters.".into()));
    }
    if pw_len > 256 {
        return Err(ApiError::BadRequest("Password must be at most 256 characters.".into()));
    }

    let user_id = uuid::Uuid::new_v4().to_string();
    let password_hash = auth::hash_password(body.password).await?;
    let inserted = sqlx::query("INSERT INTO users (id, email, password_hash, created_at) VALUES (?, ?, ?, ?)")
        .bind(&user_id)
        .bind(&email)
        .bind(&password_hash)
        .bind(db::now())
        .execute(&state.db)
        .await;
    if let Err(sqlx::Error::Database(e)) = &inserted
        && e.is_unique_violation()
    {
        return Err(ApiError::Conflict("An account with that email already exists.".into()));
    }
    inserted?;

    let token = start_session(&state, &user_id, &body.device_id, &body.device_label).await?;
    Ok(Json(SessionOut { token, user: UserOut { id: user_id, email } }))
}

pub async fn login(State(state): State<AppState>, Json(body): Json<Credentials>) -> ApiResult<Json<SessionOut>> {
    let email = normalize_email(&body.email)?;
    validate_client_id(&body.device_id, "device id")?;
    if state.login_limiter.is_blocked(&email) {
        return Err(ApiError::TooManyRequests("Too many failed attempts. Try again in a few minutes.".into()));
    }

    let user: Option<(String, String)> = sqlx::query_as("SELECT id, password_hash FROM users WHERE email = ?")
        .bind(&email)
        .fetch_optional(&state.db)
        .await?;
    let valid = match &user {
        Some((_, hash)) => auth::verify_password(body.password, hash.clone()).await?,
        None => false,
    };
    let Some((user_id, _)) = user.filter(|_| valid) else {
        state.login_limiter.record_failure(&email);
        return Err(ApiError::Unauthorized("Incorrect email or password.".into()));
    };
    state.login_limiter.reset(&email);

    let token = start_session(&state, &user_id, &body.device_id, &body.device_label).await?;
    Ok(Json(SessionOut { token, user: UserOut { id: user_id, email } }))
}

pub async fn logout(State(state): State<AppState>, user: AuthUser) -> ApiResult<StatusCode> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
        .bind(&user.token_hash)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn me(user: AuthUser) -> Json<Value> {
    Json(json!({ "user": UserOut { id: user.user_id, email: user.email } }))
}

pub async fn usage(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    let bytes_used = db::usage_bytes(&state.db, &user.user_id).await?;
    Ok(Json(json!({ "bytes_used": bytes_used, "cap_bytes": state.config.quota_bytes })))
}

/// Deletes the user and (via ON DELETE CASCADE) every session, device,
/// workspace and image row, then their image files on disk.
pub async fn delete_account(State(state): State<AppState>, user: AuthUser) -> ApiResult<StatusCode> {
    sqlx::query("DELETE FROM users WHERE id = ?").bind(&user.user_id).execute(&state.db).await?;
    let dir = state.config.images_dir().join(&user.user_id);
    match tokio::fs::remove_dir_all(&dir).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!("couldn't remove {}: {e}", dir.display()),
    }
    Ok(StatusCode::NO_CONTENT)
}

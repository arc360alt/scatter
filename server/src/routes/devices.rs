use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use crate::auth::AuthUser;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Serialize, sqlx::FromRow)]
pub struct DeviceOut {
    id: String,
    user_id: String,
    device_id: String,
    label: String,
    revoked_at: Option<String>,
    last_seen_at: String,
    created_at: String,
}

pub async fn list(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<Vec<DeviceOut>>> {
    let rows = sqlx::query_as(
        "SELECT id, user_id, device_id, label, revoked_at, last_seen_at, created_at
           FROM devices WHERE user_id = ? AND revoked_at IS NULL
          ORDER BY last_seen_at DESC",
    )
    .bind(&user.user_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
pub struct HeartbeatBody {
    label: Option<String>,
}

/// Called on startup and then periodically: refreshes "last seen". A kicked
/// device never gets here - its session was deleted, so it gets a 401 and the
/// client signs itself out.
pub async fn heartbeat(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<HeartbeatBody>,
) -> ApiResult<StatusCode> {
    let label = body.label.map(|l| l.trim().chars().take(100).collect::<String>()).filter(|l| !l.is_empty());
    sqlx::query(
        "UPDATE devices SET last_seen_at = ?, label = COALESCE(?, label) WHERE user_id = ? AND device_id = ?",
    )
    .bind(db::now())
    .bind(label)
    .bind(&user.user_id)
    .bind(&user.device_id)
    .execute(&state.db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// "Kick" a device: marks it revoked and ends every session it holds.
pub async fn revoke(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let device_id: String = sqlx::query_scalar("SELECT device_id FROM devices WHERE id = ? AND user_id = ?")
        .bind(&id)
        .bind(&user.user_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(ApiError::NotFound)?;

    let mut tx = state.db.begin().await?;
    sqlx::query("UPDATE devices SET revoked_at = ? WHERE id = ?")
        .bind(db::now())
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND device_id = ?")
        .bind(&user.user_id)
        .bind(&device_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

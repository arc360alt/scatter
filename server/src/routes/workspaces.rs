use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::validate_client_id;
use crate::auth::AuthUser;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(sqlx::FromRow)]
struct WorkspaceRow {
    id: String,
    user_id: String,
    client_workspace_id: String,
    name: String,
    data: String,
    device_id: Option<String>,
    updated_at: String,
}

/// Workspace JSON is stored and returned byte-for-byte as the client sent it
/// (RawValue, never re-serialized), so key order is preserved and the client's
/// "is local identical to cloud" string comparison stays meaningful.
#[derive(Serialize)]
pub struct WorkspaceOut {
    id: String,
    user_id: String,
    client_workspace_id: String,
    name: String,
    data: Box<RawValue>,
    device_id: Option<String>,
    updated_at: String,
}

impl TryFrom<WorkspaceRow> for WorkspaceOut {
    type Error = serde_json::Error;
    fn try_from(r: WorkspaceRow) -> Result<Self, Self::Error> {
        Ok(Self {
            data: RawValue::from_string(r.data)?,
            id: r.id,
            user_id: r.user_id,
            client_workspace_id: r.client_workspace_id,
            name: r.name,
            device_id: r.device_id,
            updated_at: r.updated_at,
        })
    }
}

const SELECT: &str =
    "SELECT id, user_id, client_workspace_id, name, data, device_id, updated_at FROM workspaces";

pub async fn list(State(state): State<AppState>, user: AuthUser) -> ApiResult<Json<Vec<WorkspaceOut>>> {
    let rows: Vec<WorkspaceRow> = sqlx::query_as(&format!("{SELECT} WHERE user_id = ?"))
        .bind(&user.user_id)
        .fetch_all(&state.db)
        .await?;
    let out = rows.into_iter().map(WorkspaceOut::try_from).collect::<Result<_, _>>()?;
    Ok(Json(out))
}

pub async fn get_one(
    State(state): State<AppState>,
    user: AuthUser,
    Path(client_id): Path<String>,
) -> ApiResult<Json<WorkspaceOut>> {
    validate_client_id(&client_id, "workspace id")?;
    let row: WorkspaceRow = sqlx::query_as(&format!("{SELECT} WHERE user_id = ? AND client_workspace_id = ?"))
        .bind(&user.user_id)
        .bind(&client_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(row.try_into()?))
}

#[derive(Deserialize)]
pub struct UpsertBody {
    name: String,
    data: Box<RawValue>,
}

pub async fn upsert(
    State(state): State<AppState>,
    user: AuthUser,
    Path(client_id): Path<String>,
    Json(body): Json<UpsertBody>,
) -> ApiResult<StatusCode> {
    validate_client_id(&client_id, "workspace id")?;
    let name: String = body.name.chars().take(200).collect();
    let data = body.data.get();
    let incoming = (data.len() + name.len()) as i64;

    let _guard = state.quota_lock.lock().await;
    let existing: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(LENGTH(CAST(data AS BLOB)) + LENGTH(CAST(name AS BLOB))), 0)
           FROM workspaces WHERE user_id = ? AND client_workspace_id = ?",
    )
    .bind(&user.user_id)
    .bind(&client_id)
    .fetch_one(&state.db)
    .await?;
    let used = db::usage_bytes(&state.db, &user.user_id).await?;
    // Shrinking writes are always allowed, so an over-quota user can still trim things down.
    if incoming > existing && used - existing + incoming > state.config.quota_bytes {
        return Err(ApiError::QuotaExceeded { cap_bytes: state.config.quota_bytes });
    }

    sqlx::query(
        "INSERT INTO workspaces (id, user_id, client_workspace_id, name, data, device_id, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (user_id, client_workspace_id) DO UPDATE SET
           name = excluded.name, data = excluded.data,
           device_id = excluded.device_id, updated_at = excluded.updated_at",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&user.user_id)
    .bind(&client_id)
    .bind(&name)
    .bind(data)
    .bind(&user.device_id)
    .bind(db::now())
    .execute(&state.db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove(
    State(state): State<AppState>,
    user: AuthUser,
    Path(client_id): Path<String>,
) -> ApiResult<StatusCode> {
    validate_client_id(&client_id, "workspace id")?;
    sqlx::query("DELETE FROM workspaces WHERE user_id = ? AND client_workspace_id = ?")
        .bind(&user.user_id)
        .bind(&client_id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

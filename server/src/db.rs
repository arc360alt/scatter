use std::path::Path;
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

/// Idempotent - safe to run on every startup.
const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS users (
    id            TEXT PRIMARY KEY,
    email         TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    created_at    TEXT NOT NULL
);

-- Only a SHA-256 of each bearer token is stored, so a leaked database can't be
-- used to log in. Each session is bound to the device that created it, which is
-- what lets "kick device" end that device's session.
CREATE TABLE IF NOT EXISTS sessions (
    token_hash   TEXT PRIMARY KEY,
    user_id      TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_id    TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    last_used_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS sessions_user_device_idx ON sessions(user_id, device_id);

CREATE TABLE IF NOT EXISTS devices (
    id           TEXT PRIMARY KEY,
    user_id      TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_id    TEXT NOT NULL,
    label        TEXT NOT NULL,
    revoked_at   TEXT,
    last_seen_at TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    UNIQUE (user_id, device_id)
);

CREATE TABLE IF NOT EXISTS workspaces (
    id                  TEXT PRIMARY KEY,
    user_id             TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    client_workspace_id TEXT NOT NULL,
    name                TEXT NOT NULL,
    data                TEXT NOT NULL,
    device_id           TEXT,
    updated_at          TEXT NOT NULL,
    UNIQUE (user_id, client_workspace_id)
);

-- Image bytes live on disk at <DATA_DIR>/images/<user_id>/<image_id>;
-- this table tracks ownership, type, and size (for the quota).
CREATE TABLE IF NOT EXISTS images (
    user_id      TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    image_id     TEXT NOT NULL,
    content_type TEXT NOT NULL,
    size         INTEGER NOT NULL,
    created_at   TEXT NOT NULL,
    PRIMARY KEY (user_id, image_id)
);
"#;

pub async fn connect(data_dir: &Path) -> anyhow::Result<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(data_dir.join("scatter.db"))
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(Duration::from_secs(5));
    let pool = SqlitePoolOptions::new().max_connections(8).connect_with(options).await?;
    sqlx::raw_sql(SCHEMA).execute(&pool).await?;
    Ok(pool)
}

/// RFC 3339 UTC with fixed millisecond precision, so timestamps also sort
/// correctly as plain strings.
pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn timestamp_days_ago(days: i64) -> String {
    (Utc::now() - chrono::Duration::days(days)).to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Total bytes a user is storing: workspace JSON + names, plus image files.
pub async fn usage_bytes(db: &SqlitePool, user_id: &str) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT
            (SELECT COALESCE(SUM(LENGTH(CAST(data AS BLOB)) + LENGTH(CAST(name AS BLOB))), 0)
               FROM workspaces WHERE user_id = ?1)
          + (SELECT COALESCE(SUM(size), 0) FROM images WHERE user_id = ?1)",
    )
    .bind(user_id)
    .fetch_one(db)
    .await
}

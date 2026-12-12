use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rand_core::{OsRng, RngCore};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use sha2::{Digest, Sha256};

use crate::db;
use crate::error::ApiError;
use crate::state::AppState;

/// Sessions not used for this long stop working (sliding expiry).
pub const SESSION_IDLE_DAYS: i64 = 90;

/// Argon2 is deliberately slow, so these run off the async executor.
pub async fn hash_password(password: String) -> anyhow::Result<String> {
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|h| h.to_string())
            .map_err(|e| anyhow::anyhow!("hashing password: {e}"))
    })
    .await?
}

pub async fn verify_password(password: String, hash: String) -> anyhow::Result<bool> {
    Ok(tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash)
            .map(|parsed| Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
            .unwrap_or(false)
    })
    .await?)
}

pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// The signed-in caller, resolved from `Authorization: Bearer <token>`.
/// Add it as a handler argument to require a valid session.
pub struct AuthUser {
    pub user_id: String,
    pub email: String,
    pub device_id: String,
    pub token_hash: String,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")))
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| ApiError::Unauthorized("Not signed in.".into()))?;
        let token_hash = hash_token(token);

        let row: Option<(String, String, String)> = sqlx::query_as(
            "SELECT s.user_id, u.email, s.device_id
               FROM sessions s JOIN users u ON u.id = s.user_id
              WHERE s.token_hash = ? AND s.last_used_at > ?",
        )
        .bind(&token_hash)
        .bind(db::timestamp_days_ago(SESSION_IDLE_DAYS))
        .fetch_optional(&state.db)
        .await?;

        let (user_id, email, device_id) =
            row.ok_or_else(|| ApiError::Unauthorized("Your session has expired. Log in again.".into()))?;

        sqlx::query("UPDATE sessions SET last_used_at = ? WHERE token_hash = ?")
            .bind(db::now())
            .bind(&token_hash)
            .execute(&state.db)
            .await?;

        Ok(Self { user_id, email, device_id, token_hash })
    }
}

/// Fixed-window limiter for failed logins, keyed by email - stops online
/// password guessing against one account without needing client IPs (which
/// are unreliable behind a reverse proxy).
pub struct LoginLimiter {
    failures: Mutex<HashMap<String, (u32, Instant)>>,
}

const MAX_FAILURES: u32 = 10;
const WINDOW: Duration = Duration::from_secs(15 * 60);

impl LoginLimiter {
    pub fn new() -> Self {
        Self { failures: Mutex::new(HashMap::new()) }
    }

    pub fn is_blocked(&self, key: &str) -> bool {
        let map = self.failures.lock().unwrap();
        map.get(key).is_some_and(|(count, start)| *count >= MAX_FAILURES && start.elapsed() < WINDOW)
    }

    pub fn record_failure(&self, key: &str) {
        let mut map = self.failures.lock().unwrap();
        if map.len() > 10_000 {
            map.retain(|_, (_, start)| start.elapsed() < WINDOW);
        }
        let entry = map.entry(key.to_string()).or_insert((0, Instant::now()));
        if entry.1.elapsed() >= WINDOW {
            *entry = (0, Instant::now());
        }
        entry.0 += 1;
    }

    pub fn reset(&self, key: &str) {
        self.failures.lock().unwrap().remove(key);
    }
}

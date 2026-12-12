use std::sync::Arc;

use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::auth::LoginLimiter;
use crate::config::Config;

pub type AppState = Arc<App>;

pub struct App {
    pub db: SqlitePool,
    pub config: Config,
    /// Held across "check quota, then write" so two concurrent uploads can't
    /// both pass the check and together overshoot the cap.
    pub quota_lock: Mutex<()>,
    pub login_limiter: LoginLimiter,
}

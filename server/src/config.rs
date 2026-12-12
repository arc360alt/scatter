use std::env;
use std::path::PathBuf;

/// Runtime configuration, read once from environment variables at startup.
/// Every value has a default, so the server runs with zero configuration.
pub struct Config {
    pub host: String,
    pub port: u16,
    pub data_dir: PathBuf,
    /// Per-user storage cap (workspace JSON + images), in bytes.
    pub quota_bytes: i64,
    pub allow_signups: bool,
    /// `None` means any origin may call the API. Auth is a bearer token, not a
    /// cookie, so a permissive CORS policy doesn't let other sites act as a user.
    pub cors_origins: Option<Vec<String>>,
}

impl Config {
    pub fn from_env() -> Self {
        let quota_mb: i64 = parse_env("QUOTA_MB", 12);
        Self {
            host: env::var("HOST").unwrap_or_else(|_| "0.0.0.0".into()),
            port: parse_env("PORT", 9189),
            data_dir: env::var("DATA_DIR").map(PathBuf::from).unwrap_or_else(|_| "./data".into()),
            quota_bytes: quota_mb * 1024 * 1024,
            allow_signups: parse_env("ALLOW_SIGNUPS", true),
            cors_origins: env::var("CORS_ORIGINS").ok().and_then(|raw| {
                let list: Vec<String> = raw
                    .split(',')
                    .map(|s| s.trim().trim_end_matches('/').to_string())
                    .filter(|s| !s.is_empty() && s != "*")
                    .collect();
                (!list.is_empty()).then_some(list)
            }),
        }
    }

    pub fn images_dir(&self) -> PathBuf {
        self.data_dir.join("images")
    }
}

fn parse_env<T: std::str::FromStr>(key: &str, default: T) -> T {
    match env::var(key) {
        Ok(raw) => raw.trim().parse().unwrap_or_else(|_| {
            tracing::warn!("ignoring invalid {key}={raw:?}, using default");
            default
        }),
        Err(_) => default,
    }
}

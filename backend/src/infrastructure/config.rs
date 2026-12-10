// infrastructure/config.rs
//
// The ONLY file in src/ permitted to read environment variables. Architecture
// test rule 10 enforces that by text search — everything else receives what it
// needs through AppContext.
//
// Two rules shape this file:
//
//   1. Parse once, at startup. A missing DATABASE_URL kills the process at
//      second zero, not at the first request an hour into a deploy.
//   2. Secrets are SecretString, never String. Debug prints "[REDACTED]", so a
//      stray `tracing::info!(?config)` cannot leak the app private key.
use std::{net::SocketAddr, path::PathBuf, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use secrecy::SecretString;
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("missing required environment variable: {0}")]
    Missing(&'static str),

    #[error("invalid value for {var}: {message}")]
    Invalid { var: &'static str, message: String },

    #[error("invalid configuration: {0}")]
    Inconsistent(String),
}

impl ConfigError {
    fn invalid(var: &'static str, message: impl Into<String>) -> Self {
        Self::Invalid {
            var,
            message: message.into(),
        }
    }
}

#[derive(Debug)]
pub struct AppConfig {
    pub server: ServerConfig,
    pub database: DatabaseConfig,
    pub valkey: ValkeyConfig,
    pub qdrant: QdrantConfig,
    pub gemini: GeminiConfig,
    pub github: GitHubAppConfig,
    pub session: SessionConfig,
    pub rate_limit: RateLimitConfig,
    pub events: EventBusConfig,
    pub indexing: IndexingConfig,
    pub chat: ChatConfig,
}

#[derive(Debug)]
pub struct ServerConfig {
    pub bind_addr: SocketAddr,
    pub public_url: String,
    pub public_origin: String,
    pub static_dir: PathBuf,
    pub trusted_proxy_hops: u8,
}

#[derive(Debug)]
pub struct DatabaseConfig {
    pub url: SecretString,
    pub max_connections: u32,
    pub acquire_timeout: Duration,
}

#[derive(Debug)]
pub struct ValkeyConfig {
    pub url: SecretString,
    pub pool_size: u32,
}

#[derive(Debug)]
pub struct QdrantConfig {
    pub url: String,
    pub api_key: SecretString,
    pub collection_prefix: String,
}

#[derive(Debug)]
pub struct GeminiConfig {
    pub api_key: SecretString,
    pub chat_model: String,
    /// `thinkingLevel` for answers, for models that think. Unset sends none,
    /// which suits the default `flash-lite` (first token in about 2 s). On
    /// `gemini-3.5-flash`, `minimal` still measured 5–28 s and `low` more.
    pub chat_thinking_level: Option<String>,
    pub embedding_model: String,
}

#[derive(Debug)]
pub struct GitHubAppConfig {
    pub app_id: u64,
    /// The App's URL slug — the last path segment of its GitHub page. The
    /// install link is built from it, and unlike `app_id` it cannot be derived
    /// from anything else we hold.
    pub app_slug: String,
    pub client_id: String,
    pub client_secret: SecretString,
    pub private_key_pem: SecretString,
    pub webhook_secret: SecretString,

    pub redirect_uri: String,
}

#[derive(Debug)]
pub struct RateLimitConfig {
    pub auth_max_requests: u32,
    pub auth_window: Duration,
    /// Questions per user per window. Each one costs an embedding and a
    /// generation, so this is a spend limit as much as an abuse limit.
    pub chat_max_requests: u32,
    pub chat_window: Duration,
    /// Deliberate refreshes (`?refresh=1`) per user per window. Each asks
    /// GitHub about every indexed repository the user can see; past the limit
    /// the list is still served, from what was last checked.
    pub refresh_max_requests: u32,
    pub refresh_window: Duration,
}

#[derive(Debug)]
pub struct EventBusConfig {
    /// Events one channel holds for a listener still working through the last
    /// one. Per event type, not shared (ADR-004).
    pub channel_capacity: usize,
}

#[derive(Debug)]
pub struct IndexingConfig {
    /// Concurrent jobs in this process (ADR-010 decision 5).
    pub workers: usize,
    pub poll_interval: Duration,
    /// A running job whose heartbeat is older than this is presumed dead and
    /// re-queued.
    pub stale_after: Duration,
    /// Must match the Qdrant collection's vector size; changing it means a new
    /// collection, so it is fixed at startup rather than read per call.
    pub embedding_dimensions: u64,
    /// Estimated tokens per embedding request. Gemini limits tokens a minute
    /// by tier (30k on the free tier); a batch over that is refused every time.
    pub embedding_batch_tokens: usize,
    pub max_file_bytes: u64,
    /// Upper bound on chunks per repository — the embedding bill for one job.
    pub max_chunks: usize,
    /// How often the sweep asks GitHub where each indexed branch is. Push
    /// webhooks report moves at once; this catches the ones that never arrive.
    pub head_check_interval: Duration,
    /// An index set to follow its branch is re-indexed once the branch has
    /// been quiet this long after moving, so a burst of pushes is one job...
    pub auto_reindex_quiet: Duration,
    /// ...or once it has been behind this long, if the branch is never quiet.
    pub auto_reindex_max_wait: Duration,
}

#[derive(Debug)]
pub struct ChatConfig {
    /// Earlier messages sent with each question, so follow-ups make sense.
    pub history_messages: usize,
    /// Chunks retrieved per question.
    pub max_sources: usize,
    pub max_question_chars: usize,
}

#[derive(Debug)]
pub struct SessionConfig {
    pub cookie_name: String,
    pub absolute_ttl: Duration,
    pub idle_ttl: Duration,
    pub refresh_threshold: Duration,
}

impl AppConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let public_url = optional("PUBLIC_URL")
            .unwrap_or_else(|| "http://localhost:3001".to_owned())
            .trim_end_matches('/')
            .to_owned();
        let bind_addr = parsed_or("BIND_ADDR", "0.0.0.0:8080")?;
        let public_origin = origin_of(&public_url)?;
        let redirect_uri = format!("{public_url}/api/auth/github/callback");

        let config = Self {
            server: ServerConfig {
                bind_addr,
                public_url,
                public_origin,
                static_dir: optional("STATIC_DIR")
                    .unwrap_or_else(|| "../frontend/out".to_owned())
                    .into(),
                trusted_proxy_hops: parsed_or("TRUSTED_PROXY_HOPS", "0")?,
            },
            database: DatabaseConfig {
                url: secret("DATABASE_URL")?,
                max_connections: parsed_or("DATABASE_MAX_CONNECTIONS", "10")?,
                acquire_timeout: seconds_or("DATABASE_ACQUIRE_TIMEOUT_SECS", "10")?,
            },
            valkey: ValkeyConfig {
                url: secret("VALKEY_URL")?,
                pool_size: parsed_or("VALKEY_POOL_SIZE", "10")?,
            },
            qdrant: QdrantConfig {
                url: required("QDRANT_URL")?,
                api_key: secret("QDRANT_API_KEY")?,
                collection_prefix: optional("QDRANT_COLLECTION_PREFIX")
                    .unwrap_or_else(|| "justaskrepo".to_owned()),
            },
            gemini: GeminiConfig {
                api_key: secret("GEMINI_API_KEY")?,
                chat_model: optional("GEMINI_CHAT_MODEL")
                    .unwrap_or_else(|| "gemini-3.5-flash-lite".to_owned()),
                chat_thinking_level: optional("GEMINI_CHAT_THINKING_LEVEL")
                    .filter(|level| !level.trim().is_empty()),
                embedding_model: optional("GEMINI_EMBEDDING_MODEL")
                    .unwrap_or_else(|| "gemini-embedding-001".to_owned()),
            },
            github: GitHubAppConfig {
                app_id: parsed("GITHUB_APP_ID")?,
                app_slug: required("GITHUB_APP_SLUG")?,
                client_id: required("GITHUB_CLIENT_ID")?,
                client_secret: secret("GITHUB_CLIENT_SECRET")?,
                private_key_pem: load_private_key()?,
                webhook_secret: secret("GITHUB_WEBHOOK_SECRET")?,
                redirect_uri,
            },
            session: SessionConfig {
                cookie_name: optional("SESSION_COOKIE_NAME")
                    .unwrap_or_else(|| "__Host-session".to_owned()),
                absolute_ttl: days_or("SESSION_ABSOLUTE_TTL_DAYS", "30")?,
                idle_ttl: days_or("SESSION_IDLE_TTL_DAYS", "7")?,
                refresh_threshold: seconds_or("SESSION_REFRESH_THRESHOLD_SECS", "300")?,
            },
            rate_limit: RateLimitConfig {
                auth_max_requests: parsed_or("AUTH_RATE_LIMIT_MAX_REQUESTS", "20")?,
                auth_window: seconds_or("AUTH_RATE_LIMIT_WINDOW_SECS", "60")?,
                chat_max_requests: parsed_or("CHAT_RATE_LIMIT_MAX_REQUESTS", "20")?,
                chat_window: seconds_or("CHAT_RATE_LIMIT_WINDOW_SECS", "60")?,
                refresh_max_requests: parsed_or("REFRESH_RATE_LIMIT_MAX_REQUESTS", "6")?,
                refresh_window: seconds_or("REFRESH_RATE_LIMIT_WINDOW_SECS", "60")?,
            },
            events: EventBusConfig {
                channel_capacity: parsed_or("EVENT_BUS_CHANNEL_CAPACITY", "256")?,
            },
            indexing: IndexingConfig {
                workers: parsed_or("INDEXING_WORKERS", "2")?,
                poll_interval: seconds_or("INDEXING_POLL_INTERVAL_SECS", "3")?,
                stale_after: seconds_or("INDEXING_STALE_AFTER_SECS", "600")?,
                embedding_dimensions: parsed_or("GEMINI_EMBEDDING_DIMENSIONS", "768")?,
                embedding_batch_tokens: parsed_or("GEMINI_EMBEDDING_BATCH_TOKENS", "20000")?,
                max_file_bytes: parsed_or("INDEXING_MAX_FILE_BYTES", "524288")?,
                max_chunks: parsed_or("INDEXING_MAX_CHUNKS", "15000")?,
                head_check_interval: seconds_or("INDEXING_HEAD_CHECK_INTERVAL_SECS", "1800")?,
                auto_reindex_quiet: seconds_or("INDEXING_AUTO_REINDEX_QUIET_SECS", "300")?,
                auto_reindex_max_wait: seconds_or("INDEXING_AUTO_REINDEX_MAX_WAIT_SECS", "3600")?,
            },
            chat: ChatConfig {
                history_messages: parsed_or("CHAT_HISTORY_MESSAGES", "8")?,
                max_sources: parsed_or("CHAT_MAX_SOURCES", "8")?,
                max_question_chars: parsed_or("CHAT_MAX_QUESTION_CHARS", "4000")?,
            },
        };

        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if self.session.idle_ttl > self.session.absolute_ttl {
            return Err(ConfigError::Inconsistent(
                "SESSION_IDLE_TTL_DAYS exceeds SESSION_ABSOLUTE_TTL_DAYS; the idle \
                 timeout would never fire"
                    .to_owned(),
            ));
        }

        if self.session.refresh_threshold >= self.session.idle_ttl {
            return Err(ConfigError::Inconsistent(
                "SESSION_REFRESH_THRESHOLD_SECS is not shorter than the idle TTL; \
                 sessions would expire before they are ever refreshed"
                    .to_owned(),
            ));
        }

        if self.rate_limit.auth_max_requests == 0 {
            return Err(ConfigError::Inconsistent(
                "AUTH_RATE_LIMIT_MAX_REQUESTS is 0, which refuses every login. To \
                 effectively disable the limit, set a large number — 0 is a typo, \
                 not a switch."
                    .to_owned(),
            ));
        }

        if self.rate_limit.auth_window.is_zero() {
            return Err(ConfigError::Inconsistent(
                "AUTH_RATE_LIMIT_WINDOW_SECS is 0; a window with no duration never \
                 refills the budget"
                    .to_owned(),
            ));
        }

        if self.events.channel_capacity == 0 {
            return Err(ConfigError::Inconsistent(
                "EVENT_BUS_CHANNEL_CAPACITY is 0; a channel that buffers nothing \
                 makes every listener lag on every event it does not read \
                 instantly. 0 is a typo, not a switch."
                    .to_owned(),
            ));
        }

        if self.rate_limit.chat_max_requests == 0 || self.rate_limit.chat_window.is_zero() {
            return Err(ConfigError::Inconsistent(
                "CHAT_RATE_LIMIT_MAX_REQUESTS and CHAT_RATE_LIMIT_WINDOW_SECS must both \
                 be above 0; either at 0 refuses every question"
                    .to_owned(),
            ));
        }

        if self.rate_limit.refresh_max_requests == 0 || self.rate_limit.refresh_window.is_zero() {
            return Err(ConfigError::Inconsistent(
                "REFRESH_RATE_LIMIT_MAX_REQUESTS and REFRESH_RATE_LIMIT_WINDOW_SECS must both \
                 be above 0; either at 0 means no refresh ever reaches GitHub"
                    .to_owned(),
            ));
        }

        if self.chat.max_sources == 0 || self.chat.max_question_chars == 0 {
            return Err(ConfigError::Inconsistent(
                "CHAT_MAX_SOURCES and CHAT_MAX_QUESTION_CHARS must be above 0".to_owned(),
            ));
        }

        if self.indexing.poll_interval.is_zero() || self.indexing.poll_interval.as_secs() > 60 {
            return Err(ConfigError::Inconsistent(format!(
                "INDEXING_POLL_INTERVAL_SECS is {}s; it must be 1 to 60. At 0 idle workers \
                 query Postgres in a busy loop, and past a minute a queued job waits that long",
                self.indexing.poll_interval.as_secs()
            )));
        }

        if self.indexing.stale_after.as_secs() < 60 {
            return Err(ConfigError::Inconsistent(format!(
                "INDEXING_STALE_AFTER_SECS is {}s; under a minute, a job busy downloading or \
                 embedding between heartbeats is presumed dead and run twice",
                self.indexing.stale_after.as_secs()
            )));
        }

        if self.indexing.max_file_bytes == 0
            || self.indexing.max_chunks == 0
            || self.indexing.embedding_batch_tokens == 0
        {
            return Err(ConfigError::Inconsistent(
                "INDEXING_MAX_FILE_BYTES, INDEXING_MAX_CHUNKS and GEMINI_EMBEDDING_BATCH_TOKENS \
                 must be above 0; at 0 every repository indexes to nothing or fails. 0 is a \
                 typo, not a switch."
                    .to_owned(),
            ));
        }

        if self.indexing.head_check_interval.as_secs() < 60 {
            return Err(ConfigError::Inconsistent(
                "INDEXING_HEAD_CHECK_INTERVAL_SECS is under 60; that is a GitHub request per \
                 indexed repository every few seconds"
                    .to_owned(),
            ));
        }

        let (quiet, max_wait) = (
            self.indexing.auto_reindex_quiet,
            self.indexing.auto_reindex_max_wait,
        );
        if quiet.as_secs() < 60 || max_wait < quiet {
            return Err(ConfigError::Inconsistent(format!(
                "INDEXING_AUTO_REINDEX_QUIET_SECS is {}s and INDEXING_AUTO_REINDEX_MAX_WAIT_SECS \
                 is {}s; the quiet window must be at least 60s, or every push starts a job, \
                 and the longest wait no shorter than it",
                quiet.as_secs(),
                max_wait.as_secs()
            )));
        }

        if self.indexing.workers == 0 {
            return Err(ConfigError::Inconsistent(
                "INDEXING_WORKERS is 0; queued jobs would never run. 0 is a typo, \
                 not a switch."
                    .to_owned(),
            ));
        }

        if !matches!(self.indexing.embedding_dimensions, 128..=3072) {
            return Err(ConfigError::Inconsistent(format!(
                "GEMINI_EMBEDDING_DIMENSIONS is {}; Gemini embeddings support 128 to 3072",
                self.indexing.embedding_dimensions
            )));
        }

        if !self
            .github
            .app_slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err(ConfigError::Inconsistent(format!(
                "GITHUB_APP_SLUG is {:?}, which is not a bare slug. It is the last \
                 path segment of the App's GitHub page — `justaskrepo`, not the \
                 whole URL. A slug with a slash in it builds an install link that \
                 points somewhere else entirely.",
                self.github.app_slug
            )));
        }

        let secure_origin = self.server.public_url.starts_with("https://")
            || self.server.public_url.starts_with("http://localhost")
            || self.server.public_url.starts_with("http://127.0.0.1");

        if self.session.cookie_name.starts_with("__Host-") && !secure_origin {
            return Err(ConfigError::Inconsistent(format!(
                "SESSION_COOKIE_NAME uses the __Host- prefix, which requires a secure \
                 origin, but PUBLIC_URL is {}. Use https, or set a plain cookie name \
                 for this environment.",
                self.server.public_url
            )));
        }

        Ok(())
    }
}

fn origin_of(public_url: &str) -> Result<String, ConfigError> {
    let url = Url::parse(public_url)
        .map_err(|e| ConfigError::invalid("PUBLIC_URL", format!("not a valid URL: {e}")))?;

    let origin = url.origin();
    if !origin.is_tuple() {
        return Err(ConfigError::invalid(
            "PUBLIC_URL",
            format!("{public_url} has no comparable origin; use an http(s) URL"),
        ));
    }

    Ok(origin.ascii_serialization())
}

fn load_private_key() -> Result<SecretString, ConfigError> {
    if let Some(encoded) = optional("GITHUB_APP_PRIVATE_KEY_B64") {
        let bytes = BASE64.decode(encoded.trim()).map_err(|e| {
            ConfigError::invalid(
                "GITHUB_APP_PRIVATE_KEY_B64",
                format!("not valid base64: {e}"),
            )
        })?;
        let pem = String::from_utf8(bytes).map_err(|_| {
            ConfigError::invalid("GITHUB_APP_PRIVATE_KEY_B64", "decoded bytes are not UTF-8")
        })?;
        return Ok(SecretString::from(pem));
    }

    if let Some(path) = optional("GITHUB_APP_PRIVATE_KEY_PATH") {
        let pem = std::fs::read_to_string(&path).map_err(|e| {
            ConfigError::invalid(
                "GITHUB_APP_PRIVATE_KEY_PATH",
                format!("cannot read {path}: {e}"),
            )
        })?;
        return Ok(SecretString::from(pem));
    }

    Err(ConfigError::Missing(
        "GITHUB_APP_PRIVATE_KEY_B64 or GITHUB_APP_PRIVATE_KEY_PATH",
    ))
}

fn optional(key: &'static str) -> Option<String> {
    match std::env::var(key) {
        Ok(value) if !value.trim().is_empty() => Some(value),
        _ => None,
    }
}

fn required(key: &'static str) -> Result<String, ConfigError> {
    optional(key).ok_or(ConfigError::Missing(key))
}

fn secret(key: &'static str) -> Result<SecretString, ConfigError> {
    required(key).map(SecretString::from)
}

fn parsed<T>(key: &'static str) -> Result<T, ConfigError>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let raw = required(key)?;
    raw.parse()
        .map_err(|e| ConfigError::invalid(key, format!("{e} (got {raw:?})")))
}

fn parsed_or<T>(key: &'static str, default: &str) -> Result<T, ConfigError>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let raw = optional(key).unwrap_or_else(|| default.to_owned());
    raw.parse()
        .map_err(|e| ConfigError::invalid(key, format!("{e} (got {raw:?})")))
}

fn seconds_or(key: &'static str, default: &str) -> Result<Duration, ConfigError> {
    parsed_or::<u64>(key, default).map(Duration::from_secs)
}

fn days_or(key: &'static str, default: &str) -> Result<Duration, ConfigError> {
    parsed_or::<u64>(key, default).map(|d| Duration::from_secs(d * 24 * 60 * 60))
}

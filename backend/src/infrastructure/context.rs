// infrastructure/context.rs
//
// AppContext — the dependency container handed to every Command/Query handler.
//
// It lives here rather than in shared_kernel/ because it holds a sqlx pool, and
// architecture rule 9 keeps framework types out of shared_kernel. That is the
// right split: shared_kernel is what a module would carry with it if it were
// extracted into its own service; a connection pool is what it would leave
// behind and rebuild.
//
// Clone is cheap by construction — every field is an Arc or an already-shared
// handle. That is what lets axum hold it as `State<AppContext>` in both route
// handlers and middleware.
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use super::{
    config::{AppConfig, RateLimitConfig},
    event_bus::EventBus,
    rate_limiter::RateLimitPolicy,
};
use qdrant_client::Qdrant;
use secrecy::{ExposeSecret, SecretString};
use sqlx::PgPool;

#[derive(Debug)]
pub struct AuthContext {
    pub cookie_name: String,
    pub absolute_ttl: Duration,
    pub idle_ttl: Duration,
    pub refresh_threshold: Duration,
    pub client_id: String,
    pub client_secret: SecretString,
    pub redirect_uri: String,
}

/// Config the `installations` module needs: the install link's slug, and the
/// credentials that mint installation tokens.
///
/// The private key never leaves this struct as anything but a `SecretString`,
/// and only `installations/infrastructure/` ever reads it.
#[derive(Debug)]
pub struct InstallationsContext {
    pub app_slug: String,
    pub app_id: u64,
    pub private_key_pem: SecretString,
}

/// The shared secret GitHub signs deliveries with. Its own struct for the same
/// reason the others are: it is one module's config, not the app's.
#[derive(Debug)]
pub struct WebhooksContext {
    pub secret: SecretString,
}

/// Config and clients for `indexing`. Its HTTP client is separate from the
/// shared one because a tarball download or an embedding batch legitimately
/// outlives the shared client's ten-second timeout.
pub struct IndexingContext {
    pub qdrant: Qdrant,
    pub collection: String,
    pub http: reqwest::Client,
    pub gemini_api_key: SecretString,
    pub embedding_model: String,
    pub embedding_dimensions: u64,
    pub workers: usize,
    pub poll_interval: Duration,
    pub stale_after: Duration,
    pub max_file_bytes: u64,
    pub max_chunks: usize,
}

impl std::fmt::Debug for IndexingContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexingContext")
            .field("collection", &self.collection)
            .field("embedding_model", &self.embedding_model)
            .field("workers", &self.workers)
            .finish_non_exhaustive()
    }
}

impl IndexingContext {
    fn new(config: &AppConfig) -> anyhow::Result<Self> {
        let qdrant = Qdrant::from_url(&grpc_url(&config.qdrant.url)?)
            .api_key(config.qdrant.api_key.expose_secret())
            // The check runs a blocking request inside `build()`, which would
            // make startup wait on Qdrant Cloud. Jobs surface a bad server.
            .skip_compatibility_check()
            .build()?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(300))
            .connect_timeout(Duration::from_secs(5))
            .user_agent("justaskrepo/0.1")
            .build()?;
        Ok(Self {
            qdrant,
            collection: format!("{}_chunks", config.qdrant.collection_prefix),
            http,
            gemini_api_key: config.gemini.api_key.clone(),
            embedding_model: config.gemini.embedding_model.clone(),
            embedding_dimensions: config.indexing.embedding_dimensions,
            workers: config.indexing.workers,
            poll_interval: config.indexing.poll_interval,
            stale_after: config.indexing.stale_after,
            max_file_bytes: config.indexing.max_file_bytes,
            max_chunks: config.indexing.max_chunks,
        })
    }
}

/// The client speaks gRPC, which Qdrant serves on 6334. Cloud URLs are usually
/// copied without a port or with the REST port 6333, and either would fail with
/// an opaque transport error, so both are pointed at 6334.
fn grpc_url(raw: &str) -> anyhow::Result<String> {
    let mut url = url::Url::parse(raw)?;
    if matches!(url.port(), None | Some(6333)) {
        url.set_port(Some(6334))
            .map_err(|()| anyhow::anyhow!("QDRANT_URL {raw:?} cannot carry a port"))?;
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

#[derive(Debug, Clone, Copy)]
pub struct RateLimits {
    pub auth: RateLimitPolicy,
}

#[derive(Clone)]
pub struct AppContext {
    pub auth: Arc<AuthContext>,
    pub installations: Arc<InstallationsContext>,
    pub webhooks: Arc<WebhooksContext>,
    pub indexing: Arc<IndexingContext>,
    pub public_origin: Arc<str>,
    pub rate_limits: RateLimits,
    pub trusted_proxy_hops: u8,
    pub db: PgPool,
    pub valkey: deadpool_redis::Pool,
    pub http: reqwest::Client,
    pub events: EventBus,
    pub started_at: Instant,
}

impl AppContext {
    pub async fn new(config: &AppConfig) -> anyhow::Result<Self> {
        let db = super::db::connect_db(&config.database).await?;
        let valkey = super::valkey::connect_valkey(&config.valkey).await?;
        let auth = Arc::new(AuthContext::from(config));
        let installations = Arc::new(InstallationsContext::from(config));
        let webhooks = Arc::new(WebhooksContext::from(config));
        let indexing = Arc::new(IndexingContext::new(config)?);
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(3))
            .user_agent("justaskrepo/0.1")
            .build()?;
        Ok(Self {
            auth,
            installations,
            webhooks,
            indexing,
            public_origin: Arc::from(config.server.public_origin.as_str()),
            rate_limits: RateLimits::from(&config.rate_limit),
            trusted_proxy_hops: config.server.trusted_proxy_hops,
            db,
            valkey,
            http,
            events: EventBus::new(config.events.channel_capacity),
            started_at: Instant::now(),
        })
    }
}
impl From<&RateLimitConfig> for RateLimits {
    fn from(config: &RateLimitConfig) -> Self {
        Self {
            auth: RateLimitPolicy {
                name: "auth",
                max_requests: config.auth_max_requests,
                window: config.auth_window,
            },
        }
    }
}

impl From<&AppConfig> for InstallationsContext {
    fn from(config: &AppConfig) -> Self {
        Self {
            app_slug: config.github.app_slug.clone(),
            app_id: config.github.app_id,
            private_key_pem: config.github.private_key_pem.clone(),
        }
    }
}

impl From<&AppConfig> for WebhooksContext {
    fn from(config: &AppConfig) -> Self {
        Self {
            secret: config.github.webhook_secret.clone(),
        }
    }
}

impl From<&AppConfig> for AuthContext {
    fn from(config: &AppConfig) -> Self {
        Self {
            cookie_name: config.session.cookie_name.clone(),
            absolute_ttl: config.session.absolute_ttl,
            idle_ttl: config.session.idle_ttl,
            refresh_threshold: config.session.refresh_threshold,
            client_id: config.github.client_id.clone(),
            client_secret: config.github.client_secret.clone(),
            redirect_uri: config.github.redirect_uri.clone(),
        }
    }
}

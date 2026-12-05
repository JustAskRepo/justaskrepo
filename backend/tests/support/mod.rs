// Plumbing for the integration tests that need the local stack: Postgres,
// Valkey and Qdrant from docker-compose.dev.yml. Every test using it is
// `#[ignore]`d, so the pre-commit hook skips them; run them with
//
//     cargo test -- --ignored
//
// Not `#[sqlx::test]`: it takes its server from DATABASE_URL, and `.env` points
// that at the hosted database. These tests read TEST_DATABASE_URL instead and
// refuse anything that is not a local `*_test` database, or a local Valkey
// database other than the server's.

#![allow(dead_code)] // each test binary uses a different subset

use std::{
    net::SocketAddr,
    path::PathBuf,
    time::{Duration, Instant},
};

use hmac::{Hmac, KeyInit, Mac};
use justaskrepo::infrastructure::{
    AppContext,
    config::{
        AppConfig, ChatConfig, DatabaseConfig, EventBusConfig, GeminiConfig, GitHubAppConfig,
        IndexingConfig, QdrantConfig, RateLimitConfig, ServerConfig, SessionConfig, ValkeyConfig,
    },
    http,
};
use secrecy::SecretString;
use sha2::Sha256;
use sqlx::{PgPool, postgres::PgPoolOptions};
use tokio::net::TcpListener;
use url::Url;
use uuid::Uuid;

pub const WEBHOOK_SECRET: &str = "integration-test-webhook-secret";

const DEFAULT_DATABASE_URL: &str =
    "postgres://justaskrepo:justaskrepo@localhost:5433/justaskrepo_test";
const DEFAULT_VALKEY_URL: &str = "redis://localhost:6379/1";
const DEFAULT_QDRANT_URL: &str = "http://localhost:6334";
const DEFAULT_QDRANT_API_KEY: &str = "local-dev-key";

/// A running server on an ephemeral port, and the context behind it.
pub struct Stack {
    pub ctx: AppContext,
    pub base: String,
    client: reqwest::Client,
}

impl Stack {
    pub fn db(&self) -> &PgPool {
        &self.ctx.db
    }

    /// Posts a webhook delivery signed with [`WEBHOOK_SECRET`].
    pub async fn webhook(&self, event: &str, body: &str) -> reqwest::Response {
        self.deliver(event, body, Some(sign(body.as_bytes()))).await
    }

    /// Posts a signed delivery under a delivery id the test chooses, as a
    /// redelivery from GitHub would arrive.
    pub async fn webhook_with_id(
        &self,
        event: &str,
        body: &str,
        delivery_id: &str,
    ) -> reqwest::Response {
        self.post(event, body, Some(sign(body.as_bytes())), delivery_id)
            .await
    }

    /// Posts a delivery with whatever signature header the test chooses.
    pub async fn deliver(
        &self,
        event: &str,
        body: &str,
        signature: Option<String>,
    ) -> reqwest::Response {
        self.post(event, body, signature, &Uuid::new_v4().to_string())
            .await
    }

    async fn post(
        &self,
        event: &str,
        body: &str,
        signature: Option<String>,
        delivery_id: &str,
    ) -> reqwest::Response {
        let mut request = self
            .client
            .post(format!("{}/api/webhooks/github", self.base))
            .header("Content-Type", "application/json")
            .header("X-GitHub-Event", event)
            .header("X-GitHub-Delivery", delivery_id)
            .body(body.to_owned());
        if let Some(signature) = signature {
            request = request.header("X-Hub-Signature-256", signature);
        }
        match request.send().await {
            Ok(response) => response,
            Err(error) => panic!("webhook request failed: {error}"),
        }
    }
}

/// Builds the context against the local stack, migrates the test database and
/// serves the full router. Event subscriptions are left to each test, so a test
/// only runs the listeners it is about.
pub async fn start() -> Stack {
    // Both rustls backends are in the tree; main.rs names one, and so must we.
    // A second test in the same process finds it installed already, which is fine.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let database_url = env_or("TEST_DATABASE_URL", DEFAULT_DATABASE_URL);
    ensure_test_database(&database_url).await;
    let valkey_url = env_or("TEST_VALKEY_URL", DEFAULT_VALKEY_URL);
    ensure_test_valkey(&valkey_url);

    let config = config(database_url, valkey_url);
    let ctx = match AppContext::new(&config).await {
        Ok(ctx) => ctx,
        Err(error) => panic!("the local stack is not reachable: {error:#}"),
    };
    if let Err(error) = sqlx::migrate!().run(&ctx.db).await {
        panic!("migrating the test database: {error}");
    }

    let listener = match TcpListener::bind("127.0.0.1:0").await {
        Ok(listener) => listener,
        Err(error) => panic!("binding a test port: {error}"),
    };
    let addr = match listener.local_addr() {
        Ok(addr) => addr,
        Err(error) => panic!("reading the test port: {error}"),
    };
    let app = http::router(ctx.clone()).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            panic!("test server stopped: {error}");
        }
    });

    Stack {
        ctx,
        base: format!("http://{addr}"),
        client: reqwest::Client::new(),
    }
}

/// `X-Hub-Signature-256` for `body`, the way GitHub computes it.
pub fn sign(body: &[u8]) -> String {
    sign_with(WEBHOOK_SECRET, body)
}

pub fn sign_with(secret: &str, body: &[u8]) -> String {
    let mut mac = match Hmac::<Sha256>::new_from_slice(secret.as_bytes()) {
        Ok(mac) => mac,
        Err(error) => panic!("keying the HMAC: {error}"),
    };
    mac.update(body);
    let digest: String = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256={digest}")
}

/// A fresh positive id. GitHub ids are BIGINTs, and rows outlive a run, so
/// they come from a UUID rather than a counter that restarts at zero.
pub fn unique_id() -> i64 {
    let bits = Uuid::new_v4().as_u128() as u64 >> 2;
    i64::try_from(bits).unwrap_or(i64::MAX)
}

/// Polls `check` until it holds or `within` runs out. Event listeners run in
/// their own tasks, so their effects arrive shortly after the response.
pub async fn eventually<F, Fut>(within: Duration, mut check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + within;
    loop {
        if check().await {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

/// The URL in `variable`, if it names a server on this machine.
fn local_url(variable: &str, raw: &str) -> Url {
    let url = match Url::parse(raw) {
        Ok(url) => url,
        Err(error) => panic!("{variable} is not a URL: {error}"),
    };
    let host = url.host_str().unwrap_or_default();
    if !matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1") {
        panic!("{variable} must point at a local server, not {host:?}");
    }
    url
}

/// Valkey's databases are numbered, and the server keeps its sessions in 0 by
/// user id. The test users' ids start at 1 too, so a test that revokes one's
/// sessions there signs out the real user with the same id.
fn ensure_test_valkey(valkey_url: &str) {
    let url = local_url("TEST_VALKEY_URL", valkey_url);
    let database = url.path().trim_start_matches('/');
    if !matches!(database.parse::<u8>(), Ok(n) if n > 0) {
        panic!(
            "TEST_VALKEY_URL must name a database other than 0, as in redis://localhost:6379/1; \
             the server keeps its sessions in 0"
        );
    }
}

/// Creates the test database on first use. Only a local server and a database
/// whose name ends in `_test` are accepted, so a stray variable can never point
/// these tests at real data.
async fn ensure_test_database(database_url: &str) {
    let url = local_url("TEST_DATABASE_URL", database_url);
    let host = url.host_str().unwrap_or_default().to_owned();
    let name = url.path().trim_start_matches('/').to_owned();
    if !name.ends_with("_test") || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        panic!("TEST_DATABASE_URL must name a database ending in _test, not {name:?}");
    }

    let mut admin_url = url.clone();
    admin_url.set_path("/postgres");
    let admin = match PgPoolOptions::new()
        .max_connections(1)
        .connect(admin_url.as_str())
        .await
    {
        Ok(pool) => pool,
        Err(error) => panic!("no Postgres at {host} — start the dev stack: {error}"),
    };
    let exists: bool =
        match sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = $1)")
            .bind(&name)
            .fetch_one(&admin)
            .await
        {
            Ok(exists) => exists,
            Err(error) => panic!("checking for the test database: {error}"),
        };
    if !exists {
        // Another test thread may win the race; "already exists" is success.
        // `name` was checked above to be letters, digits and underscores only.
        if let Err(error) = sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
            .execute(&admin)
            .await
        {
            let duplicate = error
                .as_database_error()
                .and_then(|e| e.code())
                .is_some_and(|code| code == "42P04" || code == "23505");
            if !duplicate {
                panic!("creating the test database: {error}");
            }
        }
    }
    admin.close().await;
}

fn config(database_url: String, valkey_url: String) -> AppConfig {
    let public_url = "http://localhost:3001".to_owned();
    AppConfig {
        server: ServerConfig {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            public_origin: public_url.clone(),
            public_url: public_url.clone(),
            static_dir: PathBuf::from("../frontend/out"),
            trusted_proxy_hops: 0,
        },
        database: DatabaseConfig {
            url: SecretString::from(database_url),
            max_connections: 5,
            acquire_timeout: Duration::from_secs(10),
        },
        valkey: ValkeyConfig {
            url: SecretString::from(valkey_url),
            pool_size: 4,
        },
        qdrant: QdrantConfig {
            url: env_or("TEST_QDRANT_URL", DEFAULT_QDRANT_URL),
            api_key: SecretString::from(env_or("TEST_QDRANT_API_KEY", DEFAULT_QDRANT_API_KEY)),
            collection_prefix: "justaskrepo_test".to_owned(),
        },
        gemini: GeminiConfig {
            api_key: SecretString::from("unused-in-tests"),
            chat_model: "gemini-3.5-flash-lite".to_owned(),
            chat_thinking_level: None,
            embedding_model: "gemini-embedding-001".to_owned(),
        },
        github: GitHubAppConfig {
            app_id: 1,
            app_slug: "justaskrepo-test".to_owned(),
            client_id: "test-client".to_owned(),
            client_secret: SecretString::from("unused-in-tests"),
            private_key_pem: SecretString::from("unused-in-tests"),
            webhook_secret: SecretString::from(WEBHOOK_SECRET),
            redirect_uri: format!("{public_url}/api/auth/github/callback"),
        },
        session: SessionConfig {
            cookie_name: "__Host-session".to_owned(),
            absolute_ttl: Duration::from_secs(30 * 86_400),
            idle_ttl: Duration::from_secs(7 * 86_400),
            refresh_threshold: Duration::from_secs(300),
        },
        rate_limit: RateLimitConfig {
            auth_max_requests: 20,
            auth_window: Duration::from_secs(60),
            chat_max_requests: 20,
            chat_window: Duration::from_secs(60),
            refresh_max_requests: 6,
            refresh_window: Duration::from_secs(60),
        },
        events: EventBusConfig {
            channel_capacity: 256,
        },
        indexing: IndexingConfig {
            workers: 0,
            poll_interval: Duration::from_secs(3),
            stale_after: Duration::from_secs(600),
            embedding_dimensions: 768,
            embedding_batch_tokens: 20_000,
            max_file_bytes: 524_288,
            max_chunks: 15_000,
            head_check_interval: Duration::from_secs(1800),
            auto_reindex_quiet: Duration::from_secs(300),
            auto_reindex_max_wait: Duration::from_secs(3600),
        },
        chat: ChatConfig {
            history_messages: 8,
            max_sources: 8,
            max_question_chars: 4000,
        },
    }
}

/// Rows the tests start from, written the way the owning modules would write
/// them. Runtime queries, not `query!`, so tests add nothing to `.sqlx/`.
pub mod seed {
    use sqlx::PgPool;
    use uuid::Uuid;

    use super::unique_id;

    pub async fn user(db: &PgPool) -> i64 {
        let github_id = unique_id();
        match sqlx::query_scalar(
            "INSERT INTO users (github_id, username) VALUES ($1, $2) RETURNING id",
        )
        .bind(github_id)
        .bind(format!("tester-{github_id}"))
        .fetch_one(db)
        .await
        {
            Ok(id) => id,
            Err(error) => panic!("seeding a user: {error}"),
        }
    }

    pub async fn installation(db: &PgPool) -> i64 {
        let id = unique_id();
        run(
            sqlx::query(
                "INSERT INTO installations
                     (id, account_id, account_login, account_type, repository_selection)
                 VALUES ($1, $2, 'tester', 'User', 'selected')",
            )
            .bind(id)
            .bind(unique_id()),
            db,
            "an installation",
        )
        .await;
        id
    }

    pub async fn link(db: &PgPool, user_id: i64, installation_id: i64) {
        run(
            sqlx::query(
                "INSERT INTO user_installations (user_id, installation_id) VALUES ($1, $2)",
            )
            .bind(user_id)
            .bind(installation_id),
            db,
            "a user link",
        )
        .await;
    }

    /// A repository in an installation, visible to `user_id`.
    pub async fn repository(
        db: &PgPool,
        installation_id: i64,
        user_id: i64,
        full_name: &str,
    ) -> i64 {
        let id = unique_id();
        run(
            sqlx::query(
                "INSERT INTO installation_repositories
                     (installation_id, repository_id, full_name, private, default_branch)
                 VALUES ($1, $2, $3, false, 'main')",
            )
            .bind(installation_id)
            .bind(id)
            .bind(full_name),
            db,
            "an installation repository",
        )
        .await;
        run(
            sqlx::query(
                "INSERT INTO user_repositories
                     (user_id, repository_id, installation_id, full_name, private, default_branch)
                 VALUES ($1, $2, $3, $4, false, 'main')",
            )
            .bind(user_id)
            .bind(id)
            .bind(installation_id)
            .bind(full_name),
            db,
            "user access to a repository",
        )
        .await;
        id
    }

    /// A finished job and the live index it built, level with its branch.
    pub async fn live_index(
        db: &PgPool,
        repository_id: i64,
        installation_id: i64,
        full_name: &str,
        commit_sha: &str,
    ) -> Uuid {
        let job_id = Uuid::new_v4();
        run(
            sqlx::query(
                "INSERT INTO index_jobs
                     (id, repository_id, installation_id, full_name, git_ref, commit_sha,
                      status, attempts, chunk_count, started_at, finished_at)
                 VALUES ($1, $2, $3, $4, 'HEAD', $5, 'succeeded', 1, 1, now(), now())",
            )
            .bind(job_id)
            .bind(repository_id)
            .bind(installation_id)
            .bind(full_name)
            .bind(commit_sha),
            db,
            "an index job",
        )
        .await;
        run(
            sqlx::query(
                "INSERT INTO repository_index
                     (repository_id, installation_id, current_job_id, commit_sha, chunk_count,
                      indexed_at, head_sha, head_checked_at)
                 VALUES ($1, $2, $3, $4, 1, now(), $4, now())",
            )
            .bind(repository_id)
            .bind(installation_id)
            .bind(job_id)
            .bind(commit_sha),
            db,
            "a live index",
        )
        .await;
        job_id
    }

    /// A conversation about one repository, read through `installation_id`.
    pub async fn conversation(
        db: &PgPool,
        user_id: i64,
        repository_id: i64,
        installation_id: i64,
        full_name: &str,
    ) -> Uuid {
        let id = Uuid::new_v4();
        run(
            sqlx::query("INSERT INTO conversations (id, user_id, title) VALUES ($1, $2, 'probe')")
                .bind(id)
                .bind(user_id),
            db,
            "a conversation",
        )
        .await;
        run(
            sqlx::query(
                "INSERT INTO conversation_repositories
                     (conversation_id, repository_id, installation_id, full_name)
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(id)
            .bind(repository_id)
            .bind(installation_id)
            .bind(full_name),
            db,
            "a conversation repository",
        )
        .await;
        id
    }

    async fn run(
        query: sqlx::query::Query<'_, sqlx::Postgres, sqlx::postgres::PgArguments>,
        db: &PgPool,
        what: &str,
    ) {
        if let Err(error) = query.execute(db).await {
            panic!("seeding {what}: {error}");
        }
    }
}

/// Reads tests assert on.
pub mod read {
    use sqlx::PgPool;
    use uuid::Uuid;

    pub async fn head_sha(db: &PgPool, repository_id: i64) -> Option<String> {
        match sqlx::query_scalar("SELECT head_sha FROM repository_index WHERE repository_id = $1")
            .bind(repository_id)
            .fetch_optional(db)
            .await
        {
            Ok(head) => head.flatten(),
            Err(error) => panic!("reading the head: {error}"),
        }
    }

    /// Whether the stored head has been confirmed, rather than left for the
    /// sweep to read from GitHub.
    pub async fn head_verified(db: &PgPool, repository_id: i64) -> bool {
        exists(
            db,
            "SELECT EXISTS (SELECT 1 FROM repository_index
                            WHERE repository_id = $1 AND head_checked_at IS NOT NULL)",
            repository_id,
        )
        .await
    }

    pub async fn has_live_index(db: &PgPool, repository_id: i64) -> bool {
        exists(
            db,
            "SELECT EXISTS (SELECT 1 FROM repository_index WHERE repository_id = $1)",
            repository_id,
        )
        .await
    }

    pub async fn has_installation(db: &PgPool, installation_id: i64) -> bool {
        exists(
            db,
            "SELECT EXISTS (SELECT 1 FROM installations WHERE id = $1)",
            installation_id,
        )
        .await
    }

    pub async fn has_conversation(db: &PgPool, id: Uuid) -> bool {
        match sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM conversations WHERE id = $1)")
            .bind(id)
            .fetch_one(db)
            .await
        {
            Ok(found) => found,
            Err(error) => panic!("reading a conversation: {error}"),
        }
    }

    async fn exists(db: &PgPool, sql: &'static str, id: i64) -> bool {
        match sqlx::query_scalar(sql).bind(id).fetch_one(db).await {
            Ok(found) => found,
            Err(error) => panic!("reading {sql}: {error}"),
        }
    }
}

// infrastructure/test_db.rs
//
// Postgres for the `#[ignore]`d in-crate tests of each module's SQL. They live
// in-crate for the reason auth's Valkey tests do: what they exercise is
// module-private (architecture rule 1). Run them with `cargo test -- --ignored`.
//
// A constant, not TEST_DATABASE_URL: rule 10 keeps `env::var` out of `src/`.
// It is the local server from docker-compose.dev.yml, and a database of its
// own that is created on first use, never the one the app runs against.

use sqlx::{PgPool, postgres::PgPoolOptions};

const SERVER: &str = "postgres://justaskrepo:justaskrepo@localhost:5433";

pub(crate) async fn pool() -> PgPool {
    let admin = connect("postgres").await;
    let exists: bool = match sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = 'justaskrepo_test')",
    )
    .fetch_one(&admin)
    .await
    {
        Ok(exists) => exists,
        Err(error) => panic!("checking for the test database: {error}"),
    };
    if !exists
        && let Err(error) = sqlx::query("CREATE DATABASE justaskrepo_test")
            .execute(&admin)
            .await
    {
        // Another test may have created it first.
        let duplicate = error
            .as_database_error()
            .and_then(|e| e.code())
            .is_some_and(|code| code == "42P04" || code == "23505");
        if !duplicate {
            panic!("creating the test database: {error}");
        }
    }
    admin.close().await;

    let pool = connect("justaskrepo_test").await;
    if let Err(error) = sqlx::migrate!().run(&pool).await {
        panic!("migrating the test database: {error}");
    }
    pool
}

async fn connect(database: &str) -> PgPool {
    match PgPoolOptions::new()
        .max_connections(4)
        .connect(&format!("{SERVER}/{database}"))
        .await
    {
        Ok(pool) => pool,
        Err(error) => panic!("no Postgres at {SERVER} — start docker-compose.dev.yml: {error}"),
    }
}

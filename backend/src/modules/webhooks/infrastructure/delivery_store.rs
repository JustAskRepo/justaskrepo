// Delivery ids already acted on, so a repeated delivery is acknowledged and
// skipped. GitHub sends the same `X-GitHub-Delivery` id when a delivery is
// redelivered, by hand or by a retrying proxy, and the id is the only thing
// that tells two identical bodies apart from one body sent twice.

use deadpool_redis::redis::cmd;

use crate::shared_kernel::error::AppError;

/// GitHub keeps deliveries for redelivery for three days, so a key that lives
/// that long covers every redelivery GitHub can still make.
const TTL_SECS: u64 = 259_200;

fn key(delivery_id: &str) -> String {
    format!("webhooks:delivery:{delivery_id}")
}

/// Whether this delivery is new. Valkey being unreachable counts as new: every
/// change a webhook triggers is safe to apply twice, and dropping a genuine
/// delivery is the worse failure.
pub(in crate::modules::webhooks) async fn claim(
    delivery_id: &str,
    valkey: &deadpool_redis::Pool,
) -> bool {
    let result: Result<Option<String>, AppError> = async {
        let mut conn = valkey.get().await.map_err(AppError::internal)?;
        cmd("SET")
            .arg(key(delivery_id))
            .arg(1)
            .arg("NX")
            .arg("EX")
            .arg(TTL_SECS)
            .query_async::<Option<String>>(&mut conn)
            .await
            .map_err(AppError::internal)
    }
    .await;

    match result {
        Ok(set) => set.is_some(),
        Err(error) => {
            tracing::warn!(%error, delivery_id, "could not record webhook delivery; handling it anyway");
            true
        }
    }
}

/// Forgets a delivery that failed, so redelivering it from GitHub's settings
/// page runs it again.
pub(in crate::modules::webhooks) async fn release(
    delivery_id: &str,
    valkey: &deadpool_redis::Pool,
) {
    let result: Result<(), AppError> = async {
        let mut conn = valkey.get().await.map_err(AppError::internal)?;
        cmd("DEL")
            .arg(key(delivery_id))
            .query_async::<()>(&mut conn)
            .await
            .map_err(AppError::internal)
    }
    .await;

    if let Err(error) = result {
        tracing::warn!(%error, delivery_id, "could not forget a failed webhook delivery");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use deadpool_redis::{Config, Runtime};

    /// The local Valkey the stack tests run against, on the test database index.
    const VALKEY_URL: &str = "redis://localhost:6380/1";

    #[tokio::test]
    #[ignore = "needs the local Valkey"]
    async fn a_delivery_is_claimed_once_until_it_is_released() -> Result<(), AppError> {
        let valkey = Config::from_url(VALKEY_URL)
            .create_pool(Some(Runtime::Tokio1))
            .map_err(AppError::internal)?;
        let id = format!("test-{}", uuid::Uuid::new_v4());

        assert!(claim(&id, &valkey).await);
        assert!(!claim(&id, &valkey).await);
        release(&id, &valkey).await;
        assert!(claim(&id, &valkey).await);
        release(&id, &valkey).await;
        Ok(())
    }
}

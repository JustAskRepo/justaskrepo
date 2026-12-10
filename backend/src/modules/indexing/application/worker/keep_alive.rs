// Renews a job's lease in the background while the pipeline runs.
//
// The embedding loop checks in on every batch, but resolving the commit,
// downloading the archive and chunking it have no loop to check in from, and
// together they can outlast `stale_after`. Recovery would then hand a live job
// to a second worker. Every indexing request has a timeout, so a renewing job
// is one that is still working, not one that hung.

use std::time::Duration;

use sqlx::PgPool;
use tokio::task::JoinHandle;

use crate::modules::indexing::infrastructure::job_repository::{self, Lease};

/// Stops renewing when dropped, so the lease lapses with the attempt.
pub(super) struct KeepAlive(JoinHandle<()>);

impl KeepAlive {
    pub(super) fn start(lease: Lease, db: PgPool, every: Duration) -> Self {
        // `interval` panics on zero, and a sub-second lease is no lease.
        let every = every.max(Duration::from_secs(1));
        Self(tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            tick.tick().await;
            loop {
                tick.tick().await;
                match job_repository::heartbeat(lease, &db).await {
                    Ok(true) => {}
                    // The pipeline notices at its next check and stops.
                    Ok(false) => return,
                    Err(error) => tracing::warn!(%error, "could not renew an index job's lease"),
                }
            }
        }))
    }
}

impl Drop for KeepAlive {
    fn drop(&mut self) {
        self.0.abort();
    }
}

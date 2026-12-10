// Live job progress for the UI's progress bar. Valkey rather than Postgres
// because it changes every embedding batch, nobody needs it once the job ends,
// and losing it costs a progress bar (ADR-010 decision 1).

use deadpool_redis::redis::cmd;

use crate::shared_kernel::{error::AppError, types::IndexJobId};

/// Outlives any job: a stale-job sweep fires at ten minutes, so a percentage an
/// hour old belongs to a job that is no longer running.
const TTL_SECS: u64 = 3_600;

fn key(job_id: IndexJobId) -> String {
    format!("indexing:progress:{job_id}")
}

/// Best effort. A failed write is logged and the job carries on — progress is
/// a courtesy, and failing a ten-minute job over a progress bar is backwards.
pub(in crate::modules::indexing) async fn put(
    job_id: IndexJobId,
    pct: u8,
    valkey: &deadpool_redis::Pool,
) {
    let result: Result<(), AppError> = async {
        let mut conn = valkey.get().await.map_err(AppError::internal)?;
        cmd("SET")
            .arg(key(job_id))
            .arg(pct.min(100))
            .arg("EX")
            .arg(TTL_SECS)
            .query_async::<()>(&mut conn)
            .await
            .map_err(AppError::internal)
    }
    .await;

    if let Err(error) = result {
        tracing::warn!(%error, %job_id, "could not record indexing progress");
    }
}

/// `None` when nothing was recorded or Valkey is unreachable — the UI falls
/// back to an indeterminate bar.
pub(in crate::modules::indexing) async fn get(
    job_id: IndexJobId,
    valkey: &deadpool_redis::Pool,
) -> Option<u8> {
    let mut conn = valkey.get().await.ok()?;
    cmd("GET")
        .arg(key(job_id))
        .query_async::<Option<u8>>(&mut conn)
        .await
        .ok()
        .flatten()
}

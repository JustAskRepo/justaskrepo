use sqlx::PgPool;

use crate::{
    modules::indexing::api::{GetIndexStatusQuery, IndexStatusResponse},
    shared_kernel::error::AppError,
};

use crate::modules::indexing::application::queries::list_index_statuses::summarise;
use crate::modules::indexing::domain::job::JobStatus;
use crate::modules::indexing::infrastructure::{job_repository, progress_store};

/// The list query for one repository, plus live progress while a job runs.
#[tracing::instrument(skip_all, fields(repository_id = query.repository_id.0), err)]
pub(crate) async fn run(
    query: GetIndexStatusQuery,
    db: &PgPool,
    valkey: &deadpool_redis::Pool,
) -> Result<IndexStatusResponse, AppError> {
    let ids = [query.repository_id.0];
    let (mut jobs, mut live) = tokio::try_join!(
        job_repository::latest_jobs(&ids, db),
        job_repository::live_indexes(&ids, db),
    )?;

    let job = jobs.pop();
    let running = job
        .as_ref()
        .filter(|j| j.status == JobStatus::Running)
        .map(|j| j.id);
    let mut response = summarise(query.repository_id, job, live.pop());

    if let (Some(job_id), Some(summary)) = (running, response.last_job.as_mut()) {
        summary.pct = progress_store::get(job_id, valkey).await;
    }
    Ok(response)
}

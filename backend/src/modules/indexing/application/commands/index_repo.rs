use sqlx::PgPool;

use crate::{
    modules::indexing::api::{IndexRepoCommand, IndexRepoResponse},
    shared_kernel::error::AppError,
};

use crate::modules::indexing::infrastructure::job_repository::{self, NewJob};

/// Two tries cover the one race left: the active job finishing between a
/// conflicting insert and the read of it. A third collision would mean jobs
/// finishing in microseconds, which they do not.
const ATTEMPTS: usize = 2;

#[tracing::instrument(skip_all, fields(repository_id = cmd.repository_id.0), err)]
pub(crate) async fn run(cmd: IndexRepoCommand, db: &PgPool) -> Result<IndexRepoResponse, AppError> {
    let job = NewJob {
        repository_id: cmd.repository_id,
        installation_id: cmd.installation_id,
        full_name: cmd.repo_full_name,
        git_ref: cmd.git_ref.unwrap_or_else(|| "HEAD".to_owned()),
        requested_by: cmd.requested_by,
    };

    for _ in 0..ATTEMPTS {
        if let Some(job_id) = job_repository::insert_queued(&job, db).await? {
            tracing::info!(%job_id, "index job queued");
            return Ok(IndexRepoResponse {
                job_id,
                status: "queued",
                deduped: false,
            });
        }

        if let Some(active) = job_repository::active_job(job.repository_id, db).await? {
            return Ok(IndexRepoResponse {
                job_id: active.id,
                status: active.status.as_str(),
                deduped: true,
            });
        }
    }

    Err(AppError::Conflict(
        "indexing for this repository changed state while queuing; try again".to_owned(),
    ))
}

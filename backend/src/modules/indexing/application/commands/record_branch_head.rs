use sqlx::PgPool;

use crate::modules::indexing::api::{RecordBranchHeadCommand, RecordBranchHeadResponse};
use crate::modules::indexing::domain::job::tracks_branch;
use crate::modules::indexing::infrastructure::job_repository;
use crate::shared_kernel::error::AppError;

#[tracing::instrument(skip_all, fields(repository_id = cmd.repository_id.0, branch = %cmd.branch), err)]
pub(crate) async fn run(
    cmd: RecordBranchHeadCommand,
    db: &PgPool,
) -> Result<RecordBranchHeadResponse, AppError> {
    let Some(git_ref) = job_repository::indexed_ref(cmd.repository_id, db).await? else {
        return Ok(RecordBranchHeadResponse { tracked: false });
    };
    if !tracks_branch(&git_ref, &cmd.branch, cmd.is_default_branch) {
        return Ok(RecordBranchHeadResponse { tracked: false });
    }
    job_repository::record_pushed_head(
        cmd.repository_id,
        cmd.previous_head_sha.as_deref(),
        &cmd.head_sha,
        db,
    )
    .await?;
    Ok(RecordBranchHeadResponse { tracked: true })
}

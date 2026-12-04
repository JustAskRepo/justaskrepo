use crate::infrastructure::AppContext;
use crate::modules::indexing::api::{CheckIndexHeadsCommand, CheckIndexHeadsResponse};
use crate::modules::indexing::application::freshness;
use crate::modules::indexing::infrastructure::job_repository;
use crate::shared_kernel::error::AppError;

/// More than this in one request is a sweep's job, not a person's.
const MAX_PER_REQUEST: usize = 50;

#[tracing::instrument(skip_all, fields(repositories = cmd.repository_ids.len()), err)]
pub(crate) async fn run(
    cmd: CheckIndexHeadsCommand,
    ctx: &AppContext,
) -> Result<CheckIndexHeadsResponse, AppError> {
    let ids: Vec<i64> = cmd
        .repository_ids
        .iter()
        .take(MAX_PER_REQUEST)
        .map(|r| r.0)
        .collect();
    let due = job_repository::head_checks_for(&ids, &ctx.db).await?;
    let (checked, behind) = freshness::check(due, ctx).await;
    Ok(CheckIndexHeadsResponse { checked, behind })
}

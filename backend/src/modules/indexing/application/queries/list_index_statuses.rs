use std::collections::HashMap;

use sqlx::PgPool;

use crate::{
    modules::indexing::api::{IndexJobSummary, IndexStatusResponse, ListIndexStatusesQuery},
    shared_kernel::{error::AppError, types::RepositoryId},
};

use crate::modules::indexing::domain::branch;
use crate::modules::indexing::domain::job::{Freshness, IndexStatus};
use crate::modules::indexing::infrastructure::job_repository::{self, JobRecord, LiveIndex};

#[tracing::instrument(skip_all, fields(repositories = query.repository_ids.len()), err)]
pub(crate) async fn run(
    query: ListIndexStatusesQuery,
    db: &PgPool,
) -> Result<Vec<IndexStatusResponse>, AppError> {
    let ids: Vec<i64> = query.repository_ids.iter().map(|id| id.0).collect();
    let (jobs, live) = tokio::try_join!(
        job_repository::latest_jobs(&ids, db),
        job_repository::live_indexes(&ids, db),
    )?;

    let mut jobs: HashMap<RepositoryId, JobRecord> =
        jobs.into_iter().map(|j| (j.repository_id, j)).collect();
    let mut live: HashMap<RepositoryId, LiveIndex> =
        live.into_iter().map(|l| (l.repository_id, l)).collect();

    Ok(query
        .repository_ids
        .into_iter()
        .map(|id| summarise(id, jobs.remove(&id), live.remove(&id)))
        .collect())
}

pub(crate) fn summarise(
    repository_id: RepositoryId,
    job: Option<JobRecord>,
    live: Option<LiveIndex>,
) -> IndexStatusResponse {
    let freshness = live.as_ref().map_or(Freshness::Missing, |l| {
        Freshness::of(&l.commit_sha, l.head_sha.as_deref())
    });
    let status = IndexStatus::derive(job.as_ref().map(|j| j.status), freshness);
    IndexStatusResponse {
        repository_id,
        status: status.as_str(),
        last_indexed_commit_sha: live.as_ref().map(|l| l.commit_sha.clone()),
        head_commit_sha: live.as_ref().and_then(|l| l.head_sha.clone()),
        auto_reindex: live.as_ref().is_some_and(|l| l.auto_reindex),
        branch: live.as_ref().and_then(|l| branch::named(&l.git_ref)),
        last_indexed_at: live.map(|l| l.indexed_at),
        last_job: job.map(|j| IndexJobSummary {
            id: j.id,
            status: j.status.as_str(),
            stage: j.stage.map(|s| s.as_str()),
            pct: None,
            chunk_count: j.chunk_count.and_then(|n| u32::try_from(n).ok()),
            reused_count: j.reused_count.and_then(|n| u32::try_from(n).ok()),
            branch: branch::named(&j.git_ref),
        }),
    }
}

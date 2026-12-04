use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::modules::indexing::domain::job::{FailureReason, JobStage, JobStatus, MAX_ATTEMPTS};
use crate::shared_kernel::{
    error::AppError,
    types::{IndexJobId, InstallationId, RepoFullName, RepositoryId, UserId},
};

pub(in crate::modules::indexing) struct NewJob {
    pub(in crate::modules::indexing) repository_id: RepositoryId,
    pub(in crate::modules::indexing) installation_id: InstallationId,
    pub(in crate::modules::indexing) full_name: RepoFullName,
    pub(in crate::modules::indexing) git_ref: String,
    pub(in crate::modules::indexing) requested_by: Option<UserId>,
}

#[derive(Debug, Clone)]
pub(in crate::modules::indexing) struct JobRecord {
    pub(in crate::modules::indexing) id: IndexJobId,
    pub(in crate::modules::indexing) repository_id: RepositoryId,
    pub(in crate::modules::indexing) installation_id: InstallationId,
    pub(in crate::modules::indexing) full_name: RepoFullName,
    pub(in crate::modules::indexing) git_ref: String,
    pub(in crate::modules::indexing) status: JobStatus,
    pub(in crate::modules::indexing) stage: Option<JobStage>,
}

#[derive(Debug, Clone)]
pub(in crate::modules::indexing) struct LiveIndex {
    pub(in crate::modules::indexing) repository_id: RepositoryId,
    pub(in crate::modules::indexing) commit_sha: String,
    pub(in crate::modules::indexing) head_sha: Option<String>,
    pub(in crate::modules::indexing) indexed_at: DateTime<Utc>,
}

struct JobRow {
    id: Uuid,
    repository_id: i64,
    installation_id: i64,
    full_name: String,
    git_ref: String,
    status: String,
    stage: Option<String>,
}

impl TryFrom<JobRow> for JobRecord {
    type Error = AppError;

    fn try_from(row: JobRow) -> Result<Self, AppError> {
        let status = JobStatus::parse(&row.status).ok_or_else(|| {
            AppError::internal(anyhow::anyhow!("unknown job status {:?}", row.status))
        })?;
        Ok(Self {
            id: IndexJobId(row.id),
            repository_id: RepositoryId(row.repository_id),
            installation_id: InstallationId(row.installation_id),
            full_name: RepoFullName(row.full_name),
            git_ref: row.git_ref,
            status,
            stage: row.stage.as_deref().and_then(JobStage::parse),
        })
    }
}

/// Inserts a queued job, or returns `None` when the repository already has one
/// queued or running — the partial unique index decides, not a prior read, so
/// two racing requests cannot both win (ADR-010 decision 2).
pub(in crate::modules::indexing) async fn insert_queued(
    job: &NewJob,
    db: &PgPool,
) -> Result<Option<IndexJobId>, AppError> {
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO index_jobs
            (id, repository_id, installation_id, full_name, git_ref, status, requested_by)
        VALUES ($1, $2, $3, $4, $5, 'queued', $6)
        ON CONFLICT (repository_id) WHERE status IN ('queued', 'running') DO NOTHING
        RETURNING id
        "#,
        Uuid::new_v4(),
        job.repository_id.0,
        job.installation_id.0,
        job.full_name.0,
        job.git_ref,
        job.requested_by.map(|u| u.0),
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::internal)?;

    Ok(id.map(IndexJobId))
}

pub(in crate::modules::indexing) async fn active_job(
    repository_id: RepositoryId,
    db: &PgPool,
) -> Result<Option<JobRecord>, AppError> {
    sqlx::query_as!(
        JobRow,
        r#"
        SELECT id, repository_id, installation_id, full_name, git_ref, status, stage
        FROM index_jobs
        WHERE repository_id = $1 AND status IN ('queued', 'running')
        "#,
        repository_id.0
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::internal)?
    .map(JobRecord::try_from)
    .transpose()
}

/// The most recent job for each repository asked about, one round trip for a
/// whole dashboard.
pub(in crate::modules::indexing) async fn latest_jobs(
    repository_ids: &[i64],
    db: &PgPool,
) -> Result<Vec<JobRecord>, AppError> {
    sqlx::query_as!(
        JobRow,
        r#"
        SELECT DISTINCT ON (repository_id)
            id, repository_id, installation_id, full_name, git_ref, status, stage
        FROM index_jobs
        WHERE repository_id = ANY($1)
        ORDER BY repository_id, created_at DESC
        "#,
        repository_ids
    )
    .fetch_all(db)
    .await
    .map_err(AppError::internal)?
    .into_iter()
    .map(JobRecord::try_from)
    .collect()
}

pub(in crate::modules::indexing) async fn live_indexes(
    repository_ids: &[i64],
    db: &PgPool,
) -> Result<Vec<LiveIndex>, AppError> {
    let rows = sqlx::query!(
        r#"
        SELECT repository_id, commit_sha, head_sha, indexed_at
        FROM repository_index
        WHERE repository_id = ANY($1)
        "#,
        repository_ids
    )
    .fetch_all(db)
    .await
    .map_err(AppError::internal)?;

    Ok(rows
        .into_iter()
        .map(|r| LiveIndex {
            repository_id: RepositoryId(r.repository_id),
            commit_sha: r.commit_sha,
            head_sha: r.head_sha,
            indexed_at: r.indexed_at,
        })
        .collect())
}

/// Returns jobs whose worker stopped sending heartbeats to the queue, or fails
/// them once they have used their attempts. Run before every claim, so a crash
/// recovers on the next poll of any worker.
pub(in crate::modules::indexing) async fn recover_stale(
    stale_after_secs: f64,
    db: &PgPool,
) -> Result<u64, AppError> {
    let reason = FailureReason::Internal.to_string();
    let result = sqlx::query!(
        r#"
        UPDATE index_jobs
        SET status = CASE WHEN attempts >= $2 THEN 'failed' ELSE 'queued' END,
            error = CASE WHEN attempts >= $2 THEN $3 ELSE error END,
            finished_at = CASE WHEN attempts >= $2 THEN now() ELSE NULL END,
            stage = NULL
        WHERE status = 'running'
          AND heartbeat_at < now() - make_interval(secs => $1)
        "#,
        stale_after_secs,
        MAX_ATTEMPTS,
        reason
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;

    Ok(result.rows_affected())
}

/// Claims the oldest queued job and marks it running in one statement. `SKIP
/// LOCKED` lets concurrent workers pass over a row another is claiming instead
/// of waiting on it (ADR-010 decision 1).
pub(in crate::modules::indexing) async fn claim_next(
    db: &PgPool,
) -> Result<Option<JobRecord>, AppError> {
    sqlx::query_as!(
        JobRow,
        r#"
        UPDATE index_jobs
        SET status = 'running', stage = 'cloning', attempts = attempts + 1,
            started_at = now(), heartbeat_at = now()
        WHERE id = (
            SELECT id FROM index_jobs
            WHERE status = 'queued'
            ORDER BY created_at
            FOR UPDATE SKIP LOCKED
            LIMIT 1
        )
        RETURNING id, repository_id, installation_id, full_name, git_ref, status, stage
        "#
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::internal)?
    .map(JobRecord::try_from)
    .transpose()
}

/// Moves a running job to its next stage. Doubles as a heartbeat.
pub(in crate::modules::indexing) async fn set_stage(
    job_id: IndexJobId,
    stage: JobStage,
    db: &PgPool,
) -> Result<(), AppError> {
    sqlx::query!(
        "UPDATE index_jobs SET stage = $2, heartbeat_at = now() WHERE id = $1 AND status = 'running'",
        job_id.0,
        stage.as_str()
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// Records liveness, and reports whether the job is still ours to finish. A
/// job an uninstall cancelled mid-run reads `false` here and stops.
pub(in crate::modules::indexing) async fn heartbeat(
    job_id: IndexJobId,
    db: &PgPool,
) -> Result<bool, AppError> {
    let result = sqlx::query!(
        "UPDATE index_jobs SET heartbeat_at = now() WHERE id = $1 AND status = 'running'",
        job_id.0
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(result.rows_affected() == 1)
}

pub(in crate::modules::indexing) async fn set_commit(
    job_id: IndexJobId,
    commit_sha: &str,
    db: &PgPool,
) -> Result<(), AppError> {
    sqlx::query!(
        "UPDATE index_jobs SET commit_sha = $2, heartbeat_at = now() WHERE id = $1",
        job_id.0,
        commit_sha
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// Makes this job's generation the live index and marks it succeeded, in one
/// transaction. Returns `false` without changing anything when the job is no
/// longer running — cancelled by an uninstall while it worked.
pub(in crate::modules::indexing) async fn complete(
    job: &JobRecord,
    commit_sha: &str,
    chunk_count: usize,
    db: &PgPool,
) -> Result<bool, AppError> {
    let chunk_count = i32::try_from(chunk_count).map_err(AppError::internal)?;
    let mut tx = db.begin().await.map_err(AppError::internal)?;

    let finished = sqlx::query!(
        r#"
        UPDATE index_jobs
        SET status = 'succeeded', stage = NULL, chunk_count = $2, finished_at = now()
        WHERE id = $1 AND status = 'running'
        "#,
        job.id.0,
        chunk_count
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;

    if finished.rows_affected() == 0 {
        return Ok(false);
    }

    sqlx::query!(
        r#"
        INSERT INTO repository_index
            (repository_id, installation_id, current_job_id, commit_sha, chunk_count, indexed_at,
             head_sha, head_checked_at)
        VALUES ($1, $2, $3, $4, $5, now(), $4, now())
        ON CONFLICT (repository_id) DO UPDATE SET
            installation_id = EXCLUDED.installation_id,
            current_job_id = EXCLUDED.current_job_id,
            commit_sha = EXCLUDED.commit_sha,
            chunk_count = EXCLUDED.chunk_count,
            indexed_at = EXCLUDED.indexed_at,
            head_sha = EXCLUDED.head_sha,
            head_checked_at = EXCLUDED.head_checked_at
        "#,
        job.repository_id.0,
        job.installation_id.0,
        job.id.0,
        commit_sha,
        chunk_count
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;

    tx.commit().await.map_err(AppError::internal)?;
    Ok(true)
}

pub(in crate::modules::indexing) async fn fail(
    job_id: IndexJobId,
    reason: FailureReason,
    db: &PgPool,
) -> Result<(), AppError> {
    sqlx::query!(
        r#"
        UPDATE index_jobs
        SET status = 'failed', stage = NULL, error = $2, finished_at = now()
        WHERE id = $1 AND status = 'running'
        "#,
        job_id.0,
        reason.to_string()
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// Drops the live index of every repository read through an installation and
/// cancels its active jobs. Returns how many live indexes were removed.
pub(in crate::modules::indexing) async fn purge_installation(
    installation_id: InstallationId,
    db: &PgPool,
) -> Result<u64, AppError> {
    let mut tx = db.begin().await.map_err(AppError::internal)?;

    let removed = sqlx::query!(
        "DELETE FROM repository_index WHERE installation_id = $1",
        installation_id.0
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;

    sqlx::query!(
        r#"
        UPDATE index_jobs
        SET status = 'cancelled', stage = NULL, finished_at = now()
        WHERE installation_id = $1 AND status IN ('queued', 'running')
        "#,
        installation_id.0
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;

    tx.commit().await.map_err(AppError::internal)?;
    Ok(removed.rows_affected())
}

/// The live generation of each repository that has one. Retrieval filters on
/// these job ids, so a half-written re-index is never searched.
pub(in crate::modules::indexing) async fn current_generations(
    repository_ids: &[i64],
    db: &PgPool,
) -> Result<Vec<(RepositoryId, IndexJobId)>, AppError> {
    let rows = sqlx::query!(
        r#"
        SELECT repository_id, current_job_id
        FROM repository_index
        WHERE repository_id = ANY($1)
        "#,
        repository_ids
    )
    .fetch_all(db)
    .await
    .map_err(AppError::internal)?;

    Ok(rows
        .into_iter()
        .map(|r| (RepositoryId(r.repository_id), IndexJobId(r.current_job_id)))
        .collect())
}

/// A live index whose branch head is due a check, with what is needed to ask
/// GitHub where that branch is now.
pub(in crate::modules::indexing) struct HeadCheck {
    pub(in crate::modules::indexing) repository_id: RepositoryId,
    pub(in crate::modules::indexing) installation_id: InstallationId,
    pub(in crate::modules::indexing) full_name: RepoFullName,
    pub(in crate::modules::indexing) git_ref: String,
    pub(in crate::modules::indexing) commit_sha: String,
}

/// Claims up to `limit` live indexes not checked for `older_than_secs`, by
/// stamping them checked now. Stamping first means two sweepers never check
/// the same repository, and a check that then fails waits a full interval
/// rather than retrying in a hot loop.
pub(in crate::modules::indexing) async fn claim_head_checks(
    older_than_secs: f64,
    limit: i64,
    db: &PgPool,
) -> Result<Vec<HeadCheck>, AppError> {
    let rows = sqlx::query!(
        r#"
        WITH due AS (
            SELECT repository_id FROM repository_index
            WHERE head_checked_at IS NULL
               OR head_checked_at < now() - make_interval(secs => $1)
            ORDER BY head_checked_at NULLS FIRST
            LIMIT $2
            FOR UPDATE SKIP LOCKED
        )
        UPDATE repository_index ri SET head_checked_at = now()
        FROM due, index_jobs j
        WHERE ri.repository_id = due.repository_id AND j.id = ri.current_job_id
        RETURNING ri.repository_id, ri.installation_id, j.full_name, j.git_ref, ri.commit_sha
        "#,
        older_than_secs,
        limit
    )
    .fetch_all(db)
    .await
    .map_err(AppError::internal)?;

    Ok(rows
        .into_iter()
        .map(|r| HeadCheck {
            repository_id: RepositoryId(r.repository_id),
            installation_id: InstallationId(r.installation_id),
            full_name: RepoFullName(r.full_name),
            git_ref: r.git_ref,
            commit_sha: r.commit_sha,
        })
        .collect())
}

/// The same, for named repositories regardless of when they were last checked.
pub(in crate::modules::indexing) async fn head_checks_for(
    repository_ids: &[i64],
    db: &PgPool,
) -> Result<Vec<HeadCheck>, AppError> {
    let rows = sqlx::query!(
        r#"
        UPDATE repository_index ri SET head_checked_at = now()
        FROM index_jobs j
        WHERE ri.repository_id = ANY($1) AND j.id = ri.current_job_id
        RETURNING ri.repository_id, ri.installation_id, j.full_name, j.git_ref, ri.commit_sha
        "#,
        repository_ids
    )
    .fetch_all(db)
    .await
    .map_err(AppError::internal)?;

    Ok(rows
        .into_iter()
        .map(|r| HeadCheck {
            repository_id: RepositoryId(r.repository_id),
            installation_id: InstallationId(r.installation_id),
            full_name: RepoFullName(r.full_name),
            git_ref: r.git_ref,
            commit_sha: r.commit_sha,
        })
        .collect())
}

/// The ref the live index of a repository was built from, if it has one.
pub(in crate::modules::indexing) async fn indexed_ref(
    repository_id: RepositoryId,
    db: &PgPool,
) -> Result<Option<String>, AppError> {
    sqlx::query_scalar!(
        r#"
        SELECT j.git_ref FROM repository_index ri
        JOIN index_jobs j ON j.id = ri.current_job_id
        WHERE ri.repository_id = $1
        "#,
        repository_id.0
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::internal)
}

pub(in crate::modules::indexing) async fn record_head(
    repository_id: RepositoryId,
    head_sha: &str,
    db: &PgPool,
) -> Result<(), AppError> {
    sqlx::query!(
        r#"
        UPDATE repository_index SET head_sha = $2, head_checked_at = now()
        WHERE repository_id = $1
        "#,
        repository_id.0,
        head_sha
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

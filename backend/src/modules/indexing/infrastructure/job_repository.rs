use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::modules::indexing::domain::job::{
    FailureReason, JobStage, JobStatus, Lag, MAX_ATTEMPTS,
};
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
    /// Claims so far, this one included.
    pub(in crate::modules::indexing) attempt: i32,
    /// Set once the first attempt resolves the ref; every retry indexes it.
    pub(in crate::modules::indexing) commit_sha: Option<String>,
    /// Chunks stored, and how many of them reused a vector, once it succeeds.
    pub(in crate::modules::indexing) chunk_count: Option<i32>,
    pub(in crate::modules::indexing) reused_count: Option<i32>,
}

impl JobRecord {
    pub(in crate::modules::indexing) fn lease(&self) -> Lease {
        Lease {
            job_id: self.id,
            attempt: self.attempt,
        }
    }
}

/// The fencing token for one attempt at a job. Every write a worker makes is
/// conditional on the job still running under this attempt, in the same
/// statement, so a worker that lost the job — to stale-job recovery or to an
/// uninstall — cannot touch the attempt that replaced it.
#[derive(Debug, Clone, Copy)]
pub(in crate::modules::indexing) struct Lease {
    pub(in crate::modules::indexing) job_id: IndexJobId,
    pub(in crate::modules::indexing) attempt: i32,
}

#[derive(Debug, Clone)]
pub(in crate::modules::indexing) struct LiveIndex {
    pub(in crate::modules::indexing) repository_id: RepositoryId,
    pub(in crate::modules::indexing) commit_sha: String,
    pub(in crate::modules::indexing) head_sha: Option<String>,
    pub(in crate::modules::indexing) indexed_at: DateTime<Utc>,
    pub(in crate::modules::indexing) auto_reindex: bool,
    /// The ref the live index was built from.
    pub(in crate::modules::indexing) git_ref: String,
}

struct JobRow {
    id: Uuid,
    repository_id: i64,
    installation_id: i64,
    full_name: String,
    git_ref: String,
    status: String,
    stage: Option<String>,
    attempts: i32,
    commit_sha: Option<String>,
    chunk_count: Option<i32>,
    reused_count: Option<i32>,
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
            attempt: row.attempts,
            commit_sha: row.commit_sha,
            chunk_count: row.chunk_count,
            reused_count: row.reused_count,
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
        SELECT id, repository_id, installation_id, full_name, git_ref, status, stage, attempts,
            commit_sha, chunk_count, reused_count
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
            id, repository_id, installation_id, full_name, git_ref, status, stage, attempts,
            commit_sha, chunk_count, reused_count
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
        SELECT ri.repository_id, ri.commit_sha, ri.head_sha, ri.indexed_at, ri.auto_reindex,
            j.git_ref
        FROM repository_index ri
        JOIN index_jobs j ON j.id = ri.current_job_id
        WHERE ri.repository_id = ANY($1)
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
            auto_reindex: r.auto_reindex,
            git_ref: r.git_ref,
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
/// of waiting on it (ADR-010 decision 1). The incremented `attempts` is the
/// claim's fencing token.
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
        RETURNING id, repository_id, installation_id, full_name, git_ref, status, stage, attempts,
            commit_sha, chunk_count, reused_count
        "#
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::internal)?
    .map(JobRecord::try_from)
    .transpose()
}

// Every write below returns whether it applied: `false` means the lease is
// gone and the caller must stop without writing anything else.

/// Moves a running job to its next stage. Doubles as a heartbeat.
pub(in crate::modules::indexing) async fn set_stage(
    lease: Lease,
    stage: JobStage,
    db: &PgPool,
) -> Result<bool, AppError> {
    let result = sqlx::query!(
        r#"
        UPDATE index_jobs SET stage = $3, heartbeat_at = now()
        WHERE id = $1 AND attempts = $2 AND status = 'running'
        "#,
        lease.job_id.0,
        lease.attempt,
        stage.as_str()
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(result.rows_affected() == 1)
}

/// Records liveness, and reports whether the job is still this attempt's to
/// finish.
pub(in crate::modules::indexing) async fn heartbeat(
    lease: Lease,
    db: &PgPool,
) -> Result<bool, AppError> {
    let result = sqlx::query!(
        r#"
        UPDATE index_jobs SET heartbeat_at = now()
        WHERE id = $1 AND attempts = $2 AND status = 'running'
        "#,
        lease.job_id.0,
        lease.attempt
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(result.rows_affected() == 1)
}

pub(in crate::modules::indexing) async fn set_commit(
    lease: Lease,
    commit_sha: &str,
    db: &PgPool,
) -> Result<bool, AppError> {
    let result = sqlx::query!(
        r#"
        UPDATE index_jobs SET commit_sha = $3, heartbeat_at = now()
        WHERE id = $1 AND attempts = $2 AND status = 'running'
        "#,
        lease.job_id.0,
        lease.attempt,
        commit_sha
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(result.rows_affected() == 1)
}

/// Makes this job's generation the live index and marks it succeeded, in one
/// transaction. Returns `false` without changing anything when the lease is
/// gone.
pub(in crate::modules::indexing) async fn complete(
    job: &JobRecord,
    commit_sha: &str,
    chunk_count: usize,
    reused_count: usize,
    db: &PgPool,
) -> Result<bool, AppError> {
    let chunk_count = i32::try_from(chunk_count).map_err(AppError::internal)?;
    let reused_count = i32::try_from(reused_count).map_err(AppError::internal)?;
    let mut tx = db.begin().await.map_err(AppError::internal)?;

    let finished = sqlx::query!(
        r#"
        UPDATE index_jobs
        SET status = 'succeeded', stage = NULL, chunk_count = $3, reused_count = $4,
            finished_at = now()
        WHERE id = $1 AND attempts = $2 AND status = 'running'
        "#,
        job.id.0,
        job.attempt,
        chunk_count,
        reused_count
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;

    if finished.rows_affected() == 0 {
        return Ok(false);
    }

    // A head recorded while the job ran differs from both the commit the index
    // had and the one it now has: it is newer than either, so it stays and the
    // index is stale on arrival, from now. Otherwise the branch is where it was
    // indexed. Either way the head is left unchecked, so the sweep reads the
    // branch from GitHub within a minute — which also catches a push to a
    // branch that had no index to record it against.
    sqlx::query!(
        r#"
        INSERT INTO repository_index
            (repository_id, installation_id, current_job_id, commit_sha, chunk_count, indexed_at,
             head_sha, head_checked_at)
        VALUES ($1, $2, $3, $4, $5, now(), $4, NULL)
        ON CONFLICT (repository_id) DO UPDATE SET
            installation_id = EXCLUDED.installation_id,
            current_job_id = EXCLUDED.current_job_id,
            commit_sha = EXCLUDED.commit_sha,
            chunk_count = EXCLUDED.chunk_count,
            indexed_at = EXCLUDED.indexed_at,
            head_sha = CASE
                WHEN repository_index.head_sha IS NULL
                  OR repository_index.head_sha = repository_index.commit_sha
                THEN EXCLUDED.commit_sha
                ELSE repository_index.head_sha
            END,
            stale_since = CASE
                WHEN repository_index.head_sha IS NULL
                  OR repository_index.head_sha IN (repository_index.commit_sha, EXCLUDED.commit_sha)
                THEN NULL
                ELSE now()
            END,
            head_checked_at = NULL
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
    lease: Lease,
    reason: FailureReason,
    db: &PgPool,
) -> Result<bool, AppError> {
    let result = sqlx::query!(
        r#"
        UPDATE index_jobs
        SET status = 'failed', stage = NULL, error = $3, finished_at = now()
        WHERE id = $1 AND attempts = $2 AND status = 'running'
        "#,
        lease.job_id.0,
        lease.attempt,
        reason.to_string()
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(result.rows_affected() == 1)
}

pub(in crate::modules::indexing) async fn status(
    job_id: IndexJobId,
    db: &PgPool,
) -> Result<Option<JobStatus>, AppError> {
    let raw = sqlx::query_scalar!("SELECT status FROM index_jobs WHERE id = $1", job_id.0)
        .fetch_optional(db)
        .await
        .map_err(AppError::internal)?;
    Ok(raw.as_deref().and_then(JobStatus::parse))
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

/// Drops one repository's live index and cancels its active jobs, when it was
/// read through `installation_id`. Returns whether a live index was removed.
pub(in crate::modules::indexing) async fn purge_repository(
    repository_id: RepositoryId,
    installation_id: InstallationId,
    db: &PgPool,
) -> Result<bool, AppError> {
    let mut tx = db.begin().await.map_err(AppError::internal)?;

    let removed = sqlx::query!(
        "DELETE FROM repository_index WHERE repository_id = $1 AND installation_id = $2",
        repository_id.0,
        installation_id.0
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;

    sqlx::query!(
        r#"
        UPDATE index_jobs
        SET status = 'cancelled', stage = NULL, finished_at = now()
        WHERE repository_id = $1 AND installation_id = $2 AND status IN ('queued', 'running')
        "#,
        repository_id.0,
        installation_id.0
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;

    tx.commit().await.map_err(AppError::internal)?;
    Ok(removed.rows_affected() > 0)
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

/// The repository's most recent failed job. Its generation, when one was kept,
/// holds vectors the next job copies instead of embedding again.
pub(in crate::modules::indexing) async fn latest_failed(
    repository_id: RepositoryId,
    db: &PgPool,
) -> Result<Option<IndexJobId>, AppError> {
    let id = sqlx::query_scalar!(
        r#"
        SELECT id FROM index_jobs
        WHERE repository_id = $1 AND status = 'failed'
        ORDER BY created_at DESC
        LIMIT 1
        "#,
        repository_id.0
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::internal)?;
    Ok(id.map(IndexJobId))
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

/// A head read from GitHub itself, so it is verified. Moving the head stamps
/// when it moved, and the index's staleness starts or ends with it (the times
/// an automatic re-index waits on).
pub(in crate::modules::indexing) async fn record_head(
    repository_id: RepositoryId,
    head_sha: &str,
    db: &PgPool,
) -> Result<(), AppError> {
    sqlx::query!(
        r#"
        UPDATE repository_index
        SET head_moved_at = CASE
                WHEN head_sha IS DISTINCT FROM $2 THEN now()
                ELSE head_moved_at
            END,
            stale_since = CASE
                WHEN commit_sha = $2 THEN NULL
                ELSE COALESCE(stale_since, now())
            END,
            head_sha = $2,
            head_checked_at = now()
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

/// A head a push delivery reported. It is verified only when the push started
/// from the head we hold; a gap means a delivery was lost or arrived out of
/// order, so the head is left unchecked for the sweep to read from GitHub. A
/// repeat of the delivery we already applied changes nothing. Movement and
/// staleness are stamped as in `record_head`.
pub(in crate::modules::indexing) async fn record_pushed_head(
    repository_id: RepositoryId,
    previous_head_sha: Option<&str>,
    head_sha: &str,
    db: &PgPool,
) -> Result<(), AppError> {
    sqlx::query!(
        r#"
        UPDATE repository_index
        SET head_checked_at = CASE
                WHEN head_sha = $3 THEN head_checked_at
                WHEN head_sha = $2 THEN now()
                ELSE NULL
            END,
            head_moved_at = CASE
                WHEN head_sha IS DISTINCT FROM $3 THEN now()
                ELSE head_moved_at
            END,
            stale_since = CASE
                WHEN commit_sha = $3 THEN NULL
                ELSE COALESCE(stale_since, now())
            END,
            head_sha = $3
        WHERE repository_id = $1
        "#,
        repository_id.0,
        previous_head_sha,
        head_sha
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// Turns automatic re-indexing on or off. `false` when the repository has no
/// live index to set it on.
pub(in crate::modules::indexing) async fn set_auto_reindex(
    repository_id: RepositoryId,
    enabled: bool,
    db: &PgPool,
) -> Result<bool, AppError> {
    let result = sqlx::query!(
        "UPDATE repository_index SET auto_reindex = $2 WHERE repository_id = $1",
        repository_id.0,
        enabled
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(result.rows_affected() == 1)
}

/// A live index that follows its branch and is behind it, with what a job to
/// catch it up needs.
pub(in crate::modules::indexing) struct ReindexCandidate {
    pub(in crate::modules::indexing) repository_id: RepositoryId,
    pub(in crate::modules::indexing) installation_id: InstallationId,
    pub(in crate::modules::indexing) full_name: RepoFullName,
    pub(in crate::modules::indexing) git_ref: String,
    pub(in crate::modules::indexing) lag: Lag,
}

/// Every opted-in live index behind a verified head with no job queued or
/// running. Whether each is due yet is the domain's call (`ReindexPolicy`).
pub(in crate::modules::indexing) async fn reindex_candidates(
    db: &PgPool,
) -> Result<Vec<ReindexCandidate>, AppError> {
    let rows = sqlx::query!(
        r#"
        SELECT ri.repository_id, ri.installation_id, j.full_name, j.git_ref,
               ri.head_moved_at, ri.stale_since,
               CASE WHEN latest.status = 'failed' THEN latest.created_at END
                   AS "failed_job_at?: DateTime<Utc>"
        FROM repository_index ri
        JOIN index_jobs j ON j.id = ri.current_job_id
        JOIN LATERAL (
            SELECT status, created_at FROM index_jobs
            WHERE repository_id = ri.repository_id
            ORDER BY created_at DESC
            LIMIT 1
        ) latest ON true
        WHERE ri.auto_reindex
          AND ri.head_sha <> ri.commit_sha
          AND ri.head_checked_at IS NOT NULL
          AND latest.status NOT IN ('queued', 'running')
        "#
    )
    .fetch_all(db)
    .await
    .map_err(AppError::internal)?;

    Ok(rows
        .into_iter()
        .map(|r| ReindexCandidate {
            repository_id: RepositoryId(r.repository_id),
            installation_id: InstallationId(r.installation_id),
            full_name: RepoFullName(r.full_name),
            git_ref: r.git_ref,
            lag: Lag {
                head_moved_at: r.head_moved_at,
                stale_since: r.stale_since,
                failed_job_at: r.failed_job_at,
            },
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::test_db;

    fn unique() -> i64 {
        i64::try_from(Uuid::new_v4().as_u128() as u64 >> 2).unwrap_or(i64::MAX)
    }

    fn sha(c: char) -> String {
        c.to_string().repeat(40)
    }

    /// `claim_next` takes the oldest queued job anywhere and `recover_stale`
    /// sweeps every quiet job, so tests that queue or claim take turns. Tests
    /// that only write running jobs and live indexes need not.
    static QUEUE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    async fn exec(
        db: &PgPool,
        query: sqlx::query::Query<'_, sqlx::Postgres, sqlx::postgres::PgArguments>,
    ) -> Result<(), AppError> {
        query.execute(db).await.map_err(AppError::internal)?;
        Ok(())
    }

    /// A finished job and the live index it built at `commit`, with the branch
    /// last seen at `head`.
    async fn live_index(
        db: &PgPool,
        repository_id: RepositoryId,
        installation_id: InstallationId,
        commit: &str,
        head: &str,
    ) -> Result<(), AppError> {
        let job_id = Uuid::new_v4();
        exec(
            db,
            sqlx::query(
                "INSERT INTO index_jobs
                     (id, repository_id, installation_id, full_name, git_ref, commit_sha,
                      status, attempts, chunk_count, finished_at)
                 VALUES ($1, $2, $3, 'tester/app', 'HEAD', $4, 'succeeded', 1, 1, now())",
            )
            .bind(job_id)
            .bind(repository_id.0)
            .bind(installation_id.0)
            .bind(commit),
        )
        .await?;
        exec(
            db,
            sqlx::query(
                "INSERT INTO repository_index
                     (repository_id, installation_id, current_job_id, commit_sha, chunk_count,
                      indexed_at, head_sha, head_checked_at)
                 VALUES ($1, $2, $3, $4, 1, now(), $5, now())",
            )
            .bind(repository_id.0)
            .bind(installation_id.0)
            .bind(job_id)
            .bind(commit)
            .bind(head),
        )
        .await
    }

    /// A job some worker is running, as `claim_next` would have returned it.
    async fn running_job(
        db: &PgPool,
        repository_id: RepositoryId,
        installation_id: InstallationId,
        commit: &str,
    ) -> Result<JobRecord, AppError> {
        let id = IndexJobId(Uuid::new_v4());
        exec(
            db,
            sqlx::query(
                "INSERT INTO index_jobs
                     (id, repository_id, installation_id, full_name, git_ref, commit_sha,
                      status, stage, attempts, started_at, heartbeat_at)
                 VALUES ($1, $2, $3, 'tester/app', 'HEAD', $4, 'running', 'embedding', 1,
                         now(), now())",
            )
            .bind(id.0)
            .bind(repository_id.0)
            .bind(installation_id.0)
            .bind(commit),
        )
        .await?;
        Ok(JobRecord {
            id,
            repository_id,
            installation_id,
            full_name: RepoFullName("tester/app".to_owned()),
            git_ref: "HEAD".to_owned(),
            status: JobStatus::Running,
            stage: Some(JobStage::Embedding),
            attempt: 1,
            commit_sha: Some(commit.to_owned()),
            chunk_count: None,
            reused_count: None,
        })
    }

    async fn head(
        db: &PgPool,
        repository_id: RepositoryId,
    ) -> Result<(Option<String>, bool), AppError> {
        let row: (Option<String>, bool) = sqlx::query_as(
            "SELECT head_sha, head_checked_at IS NOT NULL FROM repository_index
             WHERE repository_id = $1",
        )
        .bind(repository_id.0)
        .fetch_one(db)
        .await
        .map_err(AppError::internal)?;
        Ok(row)
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn completing_keeps_a_head_recorded_while_the_job_ran() -> Result<(), AppError> {
        let db = test_db::pool().await;
        let (repository_id, installation_id) = (RepositoryId(unique()), InstallationId(unique()));
        live_index(&db, repository_id, installation_id, &sha('a'), &sha('a')).await?;
        let job = running_job(&db, repository_id, installation_id, &sha('b')).await?;

        record_pushed_head(repository_id, Some(&sha('a')), &sha('c'), &db).await?;
        assert!(complete(&job, &sha('b'), 1, 0, &db).await?);

        assert_eq!(head(&db, repository_id).await?, (Some(sha('c')), false));
        Ok(())
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn completing_moves_an_unmoved_head_to_the_new_commit() -> Result<(), AppError> {
        let db = test_db::pool().await;
        let (repository_id, installation_id) = (RepositoryId(unique()), InstallationId(unique()));
        live_index(&db, repository_id, installation_id, &sha('a'), &sha('a')).await?;
        let job = running_job(&db, repository_id, installation_id, &sha('b')).await?;

        assert!(complete(&job, &sha('b'), 1, 0, &db).await?);

        // Unchecked even so: the sweep confirms where the branch is now.
        assert_eq!(head(&db, repository_id).await?, (Some(sha('b')), false));
        Ok(())
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn a_finished_job_reports_how_many_vectors_it_reused() -> Result<(), AppError> {
        let db = test_db::pool().await;
        let (repository_id, installation_id) = (RepositoryId(unique()), InstallationId(unique()));
        let job = running_job(&db, repository_id, installation_id, &sha('b')).await?;

        assert!(complete(&job, &sha('b'), 19, 17, &db).await?);

        let latest = latest_jobs(&[repository_id.0], &db).await?;
        let counts: Vec<_> = latest
            .iter()
            .map(|j| (j.chunk_count, j.reused_count))
            .collect();
        assert_eq!(counts, [(Some(19), Some(17))]);
        Ok(())
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn a_push_is_trusted_only_when_it_follows_the_stored_head() -> Result<(), AppError> {
        let db = test_db::pool().await;
        let (repository_id, installation_id) = (RepositoryId(unique()), InstallationId(unique()));
        live_index(&db, repository_id, installation_id, &sha('a'), &sha('a')).await?;

        record_pushed_head(repository_id, Some(&sha('a')), &sha('b'), &db).await?;
        assert_eq!(head(&db, repository_id).await?, (Some(sha('b')), true));

        // The same delivery again changes nothing.
        record_pushed_head(repository_id, Some(&sha('a')), &sha('b'), &db).await?;
        assert_eq!(head(&db, repository_id).await?, (Some(sha('b')), true));

        // A push from somewhere else: a delivery was lost, or this one is late.
        record_pushed_head(repository_id, Some(&sha('x')), &sha('d'), &db).await?;
        assert_eq!(head(&db, repository_id).await?, (Some(sha('d')), false));
        Ok(())
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn a_lost_attempt_cannot_write_once_recovery_hands_the_job_on() -> Result<(), AppError> {
        let _queue = QUEUE.lock().await;
        let db = test_db::pool().await;
        // Queued jobs and quiet running ones left by earlier runs would be
        // claimed or recovered here in place of this test's own.
        sqlx::query(
            "UPDATE index_jobs SET status = 'cancelled', stage = NULL, finished_at = now()
             WHERE status = 'queued'
                OR (status = 'running' AND heartbeat_at < now() - interval '10 minutes')",
        )
        .execute(&db)
        .await
        .map_err(AppError::internal)?;

        let repository_id = RepositoryId(unique());
        let new_job = NewJob {
            repository_id,
            installation_id: InstallationId(unique()),
            full_name: RepoFullName("tester/app".to_owned()),
            git_ref: "HEAD".to_owned(),
            requested_by: None,
        };
        let Some(job_id) = insert_queued(&new_job, &db).await? else {
            panic!("the job was not queued");
        };
        let Some(first) = claim_next(&db).await? else {
            panic!("the job was not claimed");
        };
        assert_eq!((first.id, first.attempt), (job_id, 1));
        assert!(set_commit(first.lease(), &sha('a'), &db).await?);

        // The first worker goes quiet past `stale_after`; a second claims it.
        sqlx::query("UPDATE index_jobs SET heartbeat_at = now() - interval '1 hour' WHERE id = $1")
            .bind(job_id.0)
            .execute(&db)
            .await
            .map_err(AppError::internal)?;
        assert_eq!(recover_stale(600.0, &db).await?, 1);
        let Some(second) = claim_next(&db).await? else {
            panic!("the recovered job was not claimed again");
        };
        assert_eq!((second.id, second.attempt), (job_id, 2));
        assert_eq!(
            second.commit_sha,
            Some(sha('a')),
            "a retry keeps its commit"
        );

        assert!(!heartbeat(first.lease(), &db).await?);
        assert!(!set_stage(first.lease(), JobStage::Embedding, &db).await?);
        assert!(!set_commit(first.lease(), &sha('b'), &db).await?);
        assert!(!fail(first.lease(), FailureReason::Internal, &db).await?);
        assert!(!complete(&first, &sha('a'), 1, 0, &db).await?);

        assert!(heartbeat(second.lease(), &db).await?);
        assert!(complete(&second, &sha('a'), 1, 0, &db).await?);
        assert_eq!(status(job_id, &db).await?, Some(JobStatus::Succeeded));
        assert_eq!(
            current_generations(&[repository_id.0], &db).await?,
            vec![(repository_id, job_id)]
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn purging_a_repository_leaves_its_neighbours_alone() -> Result<(), AppError> {
        let _queue = QUEUE.lock().await;
        let db = test_db::pool().await;
        let installation_id = InstallationId(unique());
        let (gone, kept) = (RepositoryId(unique()), RepositoryId(unique()));
        for repository_id in [gone, kept] {
            live_index(&db, repository_id, installation_id, &sha('a'), &sha('a')).await?;
        }
        let queued = NewJob {
            repository_id: gone,
            installation_id,
            full_name: RepoFullName("tester/app".to_owned()),
            git_ref: "HEAD".to_owned(),
            requested_by: None,
        };
        let Some(job_id) = insert_queued(&queued, &db).await? else {
            panic!("the job was not queued");
        };

        assert!(
            !purge_repository(gone, InstallationId(unique()), &db).await?,
            "another installation's purge must not touch it"
        );
        assert!(purge_repository(gone, installation_id, &db).await?);

        let live: Vec<RepositoryId> = current_generations(&[gone.0, kept.0], &db)
            .await?
            .into_iter()
            .map(|(repository_id, _)| repository_id)
            .collect();
        assert_eq!(live, vec![kept]);
        assert_eq!(status(job_id, &db).await?, Some(JobStatus::Cancelled));
        Ok(())
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn an_uninstall_fences_out_the_running_attempt() -> Result<(), AppError> {
        let db = test_db::pool().await;
        let installation_id = InstallationId(unique());
        let job_id = IndexJobId(Uuid::new_v4());
        sqlx::query(
            "INSERT INTO index_jobs
                 (id, repository_id, installation_id, full_name, git_ref, status, stage,
                  attempts, started_at, heartbeat_at)
             VALUES ($1, $2, $3, 'tester/app', 'HEAD', 'running', 'embedding', 1, now(), now())",
        )
        .bind(job_id.0)
        .bind(unique())
        .bind(installation_id.0)
        .execute(&db)
        .await
        .map_err(AppError::internal)?;
        let lease = Lease { job_id, attempt: 1 };

        assert!(heartbeat(lease, &db).await?);
        purge_installation(installation_id, &db).await?;

        assert!(!heartbeat(lease, &db).await?);
        assert_eq!(status(job_id, &db).await?, Some(JobStatus::Cancelled));
        Ok(())
    }

    /// Whether the head has a move time and the index a stale-since time.
    async fn stamps(db: &PgPool, repository_id: RepositoryId) -> Result<(bool, bool), AppError> {
        sqlx::query_as(
            "SELECT head_moved_at IS NOT NULL, stale_since IS NOT NULL FROM repository_index
             WHERE repository_id = $1",
        )
        .bind(repository_id.0)
        .fetch_one(db)
        .await
        .map_err(AppError::internal)
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn a_head_that_moves_off_the_commit_starts_staleness_and_one_back_on_it_ends_it()
    -> Result<(), AppError> {
        let db = test_db::pool().await;
        let (repository_id, installation_id) = (RepositoryId(unique()), InstallationId(unique()));
        live_index(&db, repository_id, installation_id, &sha('a'), &sha('a')).await?;
        assert_eq!(stamps(&db, repository_id).await?, (false, false));

        record_head(repository_id, &sha('b'), &db).await?;
        assert_eq!(stamps(&db, repository_id).await?, (true, true));

        record_pushed_head(repository_id, Some(&sha('b')), &sha('a'), &db).await?;
        assert_eq!(stamps(&db, repository_id).await?, (true, false));
        Ok(())
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn completing_behind_a_newer_head_is_stale_from_then() -> Result<(), AppError> {
        let db = test_db::pool().await;
        let (repository_id, installation_id) = (RepositoryId(unique()), InstallationId(unique()));
        live_index(&db, repository_id, installation_id, &sha('a'), &sha('a')).await?;
        let job = running_job(&db, repository_id, installation_id, &sha('b')).await?;
        record_pushed_head(repository_id, Some(&sha('a')), &sha('c'), &db).await?;

        assert!(complete(&job, &sha('b'), 1, 0, &db).await?);
        assert_eq!(stamps(&db, repository_id).await?, (true, true));
        Ok(())
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn only_opted_in_indexes_behind_a_verified_head_and_idle_are_candidates()
    -> Result<(), AppError> {
        let db = test_db::pool().await;
        let installation_id = InstallationId(unique());
        let behind_by = |head: char| {
            let db = db.clone();
            async move {
                let repository_id = RepositoryId(unique());
                live_index(&db, repository_id, installation_id, &sha('a'), &sha('a')).await?;
                record_head(repository_id, &sha(head), &db).await?;
                Ok::<_, AppError>(repository_id)
            }
        };

        let follows = behind_by('b').await?;
        assert!(set_auto_reindex(follows, true, &db).await?);
        let not_opted_in = behind_by('b').await?;
        let busy = behind_by('b').await?;
        set_auto_reindex(busy, true, &db).await?;
        running_job(&db, busy, installation_id, &sha('b')).await?;
        let unverified = behind_by('a').await?;
        set_auto_reindex(unverified, true, &db).await?;
        record_pushed_head(unverified, Some(&sha('x')), &sha('b'), &db).await?;
        let failed = behind_by('b').await?;
        set_auto_reindex(failed, true, &db).await?;
        let job = running_job(&db, failed, installation_id, &sha('b')).await?;
        fail(job.lease(), FailureReason::TooLarge, &db).await?;
        assert!(!set_auto_reindex(RepositoryId(unique()), true, &db).await?);

        let candidates = reindex_candidates(&db).await?;
        let lag = |id: RepositoryId| {
            candidates
                .iter()
                .find(|c| c.repository_id == id)
                .map(|c| c.lag)
        };
        assert!(lag(follows).is_some_and(|l| l.stale_since.is_some() && l.failed_job_at.is_none()));
        assert!(lag(failed).is_some_and(|l| l.failed_job_at.is_some()));
        for skipped in [not_opted_in, busy, unverified] {
            assert!(lag(skipped).is_none());
        }
        Ok(())
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn the_live_index_reports_the_branch_it_was_built_from() -> Result<(), AppError> {
        let db = test_db::pool().await;
        let (repository_id, installation_id) = (RepositoryId(unique()), InstallationId(unique()));
        assert_eq!(indexed_ref(repository_id, &db).await?, None);

        live_index(&db, repository_id, installation_id, &sha('a'), &sha('a')).await?;
        exec(
            &db,
            sqlx::query(
                "UPDATE index_jobs SET git_ref = 'dev' WHERE id =
                     (SELECT current_job_id FROM repository_index WHERE repository_id = $1)",
            )
            .bind(repository_id.0),
        )
        .await?;

        assert_eq!(
            indexed_ref(repository_id, &db).await?.as_deref(),
            Some("dev")
        );
        let live = live_indexes(&[repository_id.0], &db).await?;
        assert_eq!(live.first().map(|l| l.git_ref.as_str()), Some("dev"));
        Ok(())
    }
}

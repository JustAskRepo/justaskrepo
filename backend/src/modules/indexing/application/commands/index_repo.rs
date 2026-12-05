use sqlx::PgPool;

use crate::{
    infrastructure::AppContext,
    modules::{
        indexing::api::{BranchChoice, IndexRepoCommand, IndexRepoResponse},
        installations::{GetInstallationTokenQuery, handle_get_installation_token},
    },
    shared_kernel::error::AppError,
};

use crate::modules::indexing::domain::branch::{self, DEFAULT_REF};
use crate::modules::indexing::infrastructure::github_source;
use crate::modules::indexing::infrastructure::job_repository::{self, NewJob};

/// Two tries cover the one race left: the active job finishing between a
/// conflicting insert and the read of it. A third collision would mean jobs
/// finishing in microseconds, which they do not.
const ATTEMPTS: usize = 2;

/// A person's request: a branch named in it is checked with GitHub first.
pub(crate) async fn handle(
    cmd: IndexRepoCommand,
    ctx: &AppContext,
) -> Result<IndexRepoResponse, AppError> {
    if let BranchChoice::Named(name) = &cmd.branch {
        check_branch(&cmd, name, ctx).await?;
    }
    run(cmd, &ctx.db).await
}

async fn check_branch(
    cmd: &IndexRepoCommand,
    name: &str,
    ctx: &AppContext,
) -> Result<(), AppError> {
    let no_such_branch = || {
        AppError::Validation(format!(
            "{} has no branch named {name}.",
            cmd.repo_full_name
        ))
    };
    if !branch::is_branch_name(name) {
        return Err(no_such_branch());
    }
    let token = handle_get_installation_token(
        GetInstallationTokenQuery {
            installation_id: cmd.installation_id,
        },
        ctx,
    )
    .await?
    .token;
    match github_source::resolve_commit(&cmd.repo_full_name, name, &token, &ctx.indexing.http).await
    {
        Err(AppError::NotFound { resource: "branch" }) => Err(no_such_branch()),
        other => other.map(drop),
    }
}

/// Queues the job. The worker reads where the branch is when it runs.
#[tracing::instrument(skip_all, fields(repository_id = cmd.repository_id.0), err)]
pub(crate) async fn run(cmd: IndexRepoCommand, db: &PgPool) -> Result<IndexRepoResponse, AppError> {
    let git_ref = match cmd.branch {
        BranchChoice::Current => job_repository::indexed_ref(cmd.repository_id, db)
            .await?
            .unwrap_or_else(|| DEFAULT_REF.to_owned()),
        BranchChoice::Default => DEFAULT_REF.to_owned(),
        BranchChoice::Named(name) if branch::is_branch_name(&name) => name,
        BranchChoice::Named(name) => {
            return Err(AppError::Validation(format!(
                "{name:?} isn't a branch name."
            )));
        }
    };
    let job = NewJob {
        repository_id: cmd.repository_id,
        installation_id: cmd.installation_id,
        full_name: cmd.repo_full_name,
        git_ref,
        requested_by: cmd.requested_by,
    };

    for _ in 0..ATTEMPTS {
        if let Some(job_id) = job_repository::insert_queued(&job, db).await? {
            tracing::info!(%job_id, "index job queued");
            return Ok(IndexRepoResponse {
                job_id,
                status: "queued",
                deduped: false,
                branch: branch::named(&job.git_ref),
            });
        }

        if let Some(active) = job_repository::active_job(job.repository_id, db).await? {
            return Ok(IndexRepoResponse {
                job_id: active.id,
                status: active.status.as_str(),
                deduped: true,
                branch: branch::named(&active.git_ref),
            });
        }
    }

    Err(AppError::Conflict(
        "indexing for this repository changed state while queuing; try again".to_owned(),
    ))
}

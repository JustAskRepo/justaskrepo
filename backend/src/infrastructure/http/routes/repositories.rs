use std::collections::HashMap;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post, put},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    infrastructure::{
        AppContext,
        http::middleware::CurrentUser,
        rate_limiter::{self, RateLimitDecision},
    },
    modules::indexing::{
        BranchChoice, CheckIndexHeadsCommand, GetIndexStatusQuery, IndexRepoCommand,
        IndexStatusResponse, ListIndexStatusesQuery, SetAutoReindexCommand,
        handle_check_index_heads, handle_get_index_status, handle_index_repo,
        handle_list_index_statuses, handle_set_auto_reindex,
    },
    modules::installations::{
        ListUserRepositoriesQuery, RefreshUserInstallationsCommand, UserRepositoryResponse,
        handle_list_user_repositories, handle_refresh_user_installations,
    },
    shared_kernel::{
        error::AppError,
        types::{RepositoryId, UserId},
    },
};

/// Mounted behind `require_session` — a repository list is a statement about
/// who is asking.
pub fn protected_routes() -> Router<AppContext> {
    Router::new()
        .route("/repositories", get(list_repositories))
        .route("/repositories/{id}/index", post(index_repository))
        .route("/repositories/{id}/status", get(repository_status))
        .route("/repositories/{id}/auto-reindex", put(set_auto_reindex))
}

/// The dashboard row. Two modules' data in one shape: identity and visibility
/// from `installations`, index state from `indexing`, zipped by repository id.
///
/// `repository_id` is a string because that is what the frontend's `RepoSummary`
/// declares and what it puts in URLs. GitHub's ids are comfortably inside
/// JavaScript's safe integer range today, and sending them as text means they
/// still are on the day they are not.
#[derive(Debug, Serialize)]
struct RepoSummary {
    repository_id: String,
    owner_login: String,
    name: String,
    full_name: String,
    is_private: bool,
    default_branch: String,
    current_index_status: &'static str,
    last_indexed_commit_sha: Option<String>,
    head_commit_sha: Option<String>,
    last_indexed_at: Option<String>,
    auto_reindex: bool,
    /// The branch the live index follows; `null` for the default branch.
    indexed_branch: Option<String>,
}

/// Refreshes before it reads, then reads.
///
/// Two calls into one module rather than one, because the module may not
/// orchestrate itself and this route may (ARCHITECTURE.md §5.1). The refresh is
/// throttled inside the command, so this is not a GitHub request per poll.
///
/// A failed refresh is logged and ignored: the stored access is still the best
/// answer available, and a GitHub outage should not blank someone's dashboard.
///
/// A deliberate refresh (`?refresh=1`) also asks GitHub where each indexed
/// branch is now, so "is anything out of date?" is answered from GitHub rather
/// than from the last sweep (ADR-010 decision 6). Deliberate refreshes are
/// rate-limited per user; past the limit the list is served as a normal load
/// would, rather than refused.
async fn list_repositories(
    State(ctx): State<AppContext>,
    Query(params): Query<ListParams>,
    user: CurrentUser,
) -> Result<Json<Vec<RepoSummary>>, AppError> {
    let force = params.force() && refresh_allowed(user.user_id, &ctx).await;
    match handle_refresh_user_installations(
        RefreshUserInstallationsCommand {
            user_id: user.user_id,
            force,
        },
        &ctx,
    )
    .await
    {
        Ok(refreshed) => tracing::debug!(
            synced = refreshed.synced,
            skipped = refreshed.skipped,
            "grants refreshed before listing"
        ),
        Err(error) => tracing::warn!(%error, "refresh failed; serving stored access"),
    }

    let repositories = handle_list_user_repositories(
        ListUserRepositoriesQuery {
            user_id: user.user_id,
        },
        &ctx,
    )
    .await?;

    if force {
        let checked = handle_check_index_heads(
            CheckIndexHeadsCommand {
                repository_ids: repositories.iter().map(|r| r.repository_id).collect(),
            },
            &ctx,
        )
        .await;
        match checked {
            Ok(heads) => tracing::debug!(
                checked = heads.checked,
                behind = heads.behind,
                "branch heads checked on refresh"
            ),
            Err(error) => tracing::warn!(%error, "branch head check failed; serving last known"),
        }
    }

    let mut statuses: HashMap<RepositoryId, IndexStatusResponse> = handle_list_index_statuses(
        ListIndexStatusesQuery {
            repository_ids: repositories.iter().map(|r| r.repository_id).collect(),
        },
        &ctx,
    )
    .await?
    .into_iter()
    .map(|s| (s.repository_id, s))
    .collect();

    Ok(Json(
        repositories
            .into_iter()
            .map(|repo| {
                let status = statuses.remove(&repo.repository_id);
                summarise(repo, status)
            })
            .collect(),
    ))
}

/// The row assembled from both modules. A repository `indexing` has no answer
/// for is `never_indexed`, which is the true answer rather than a placeholder.
fn summarise(repo: UserRepositoryResponse, status: Option<IndexStatusResponse>) -> RepoSummary {
    let (current_index_status, last_indexed_commit_sha, head_commit_sha, last_indexed_at) =
        match &status {
            Some(s) => (
                s.status,
                s.last_indexed_commit_sha.clone(),
                s.head_commit_sha.clone(),
                s.last_indexed_at,
            ),
            None => ("never_indexed", None, None, None),
        };
    RepoSummary {
        repository_id: repo.repository_id.0.to_string(),
        owner_login: repo.owner_login,
        name: repo.name,
        full_name: repo.full_name.0,
        is_private: repo.is_private,
        default_branch: repo.default_branch,
        current_index_status,
        last_indexed_commit_sha,
        head_commit_sha,
        last_indexed_at: last_indexed_at.map(|t| t.to_rfc3339()),
        auto_reindex: status.as_ref().is_some_and(|s| s.auto_reindex),
        indexed_branch: status.and_then(|s| s.branch),
    }
}

#[derive(Debug, Deserialize)]
struct AutoReindexBody {
    enabled: bool,
}

/// `204`: stored. Turning it on for a repository that has never been indexed
/// is `409`, which the prompt reports as "index this repository first".
async fn set_auto_reindex(
    State(ctx): State<AppContext>,
    Path(id): Path<i64>,
    user: CurrentUser,
    Json(body): Json<AutoReindexBody>,
) -> Result<StatusCode, AppError> {
    let repo = visible_repository(&ctx, user.user_id, id).await?;
    handle_set_auto_reindex(
        SetAutoReindexCommand {
            repository_id: repo.repository_id,
            enabled: body.enabled,
        },
        &ctx,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The repository, if this user may see it. Asking `installations` is the
/// authorization `indexing` deliberately does not do (ADR-009 §5, ADR-010):
/// a repository the list does not show is answered `404`, the same as one that
/// does not exist, so the response does not confirm private repositories.
async fn visible_repository(
    ctx: &AppContext,
    user_id: UserId,
    repository_id: i64,
) -> Result<UserRepositoryResponse, AppError> {
    handle_list_user_repositories(ListUserRepositoriesQuery { user_id }, ctx)
        .await?
        .into_iter()
        .find(|r| r.repository_id.0 == repository_id)
        .ok_or(AppError::NotFound {
            resource: "repository",
        })
}

#[derive(Debug, Serialize)]
struct EnqueueIndexResponse {
    job_id: String,
    status: &'static str,
    repository_id: String,
    deduped: bool,
    /// The branch the job indexes; `null` for the default branch.
    branch: Option<String>,
}

/// No body, or no `branch`, re-indexes the branch the index already follows.
#[derive(Debug, Default, Deserialize)]
struct IndexBody {
    branch: Option<String>,
}

/// `202 Accepted`: the job is queued, not done. Naming the default branch is
/// the default branch, so the index follows it through a rename.
async fn index_repository(
    State(ctx): State<AppContext>,
    Path(id): Path<i64>,
    user: CurrentUser,
    body: Option<Json<IndexBody>>,
) -> Result<(StatusCode, Json<EnqueueIndexResponse>), AppError> {
    let repo = visible_repository(&ctx, user.user_id, id).await?;
    let branch = match body.map(|Json(b)| b).unwrap_or_default().branch {
        None => BranchChoice::Current,
        Some(name) if name == repo.default_branch => BranchChoice::Default,
        Some(name) => BranchChoice::Named(name),
    };
    let queued = handle_index_repo(
        IndexRepoCommand {
            repository_id: repo.repository_id,
            installation_id: repo.installation_id,
            repo_full_name: repo.full_name,
            branch,
            requested_by: Some(user.user_id),
        },
        &ctx,
    )
    .await?;

    Ok((
        StatusCode::ACCEPTED,
        Json(EnqueueIndexResponse {
            job_id: queued.job_id.to_string(),
            status: queued.status,
            repository_id: repo.repository_id.0.to_string(),
            deduped: queued.deduped,
            branch: queued.branch,
        }),
    ))
}

#[derive(Debug, Serialize)]
struct RepoStatus {
    repository_id: String,
    current_index_status: &'static str,
    last_indexed_commit_sha: Option<String>,
    head_commit_sha: Option<String>,
    last_indexed_at: Option<DateTime<Utc>>,
    auto_reindex: bool,
    indexed_branch: Option<String>,
    last_index_job: Option<IndexJob>,
}

#[derive(Debug, Serialize)]
struct IndexJob {
    id: String,
    status: &'static str,
    current_stage: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pct: Option<u8>,
    chunk_count: Option<u32>,
    reused_count: Option<u32>,
    branch: Option<String>,
}

async fn repository_status(
    State(ctx): State<AppContext>,
    Path(id): Path<i64>,
    user: CurrentUser,
) -> Result<Json<RepoStatus>, AppError> {
    let repo = visible_repository(&ctx, user.user_id, id).await?;
    let status = handle_get_index_status(
        GetIndexStatusQuery {
            repository_id: repo.repository_id,
        },
        &ctx,
    )
    .await?;

    Ok(Json(RepoStatus {
        repository_id: status.repository_id.0.to_string(),
        current_index_status: status.status,
        last_indexed_commit_sha: status.last_indexed_commit_sha,
        head_commit_sha: status.head_commit_sha,
        last_indexed_at: status.last_indexed_at,
        auto_reindex: status.auto_reindex,
        indexed_branch: status.branch,
        last_index_job: status.last_job.map(|job| IndexJob {
            id: job.id.to_string(),
            status: job.status,
            current_stage: job.stage,
            pct: job.pct,
            chunk_count: job.chunk_count,
            reused_count: job.reused_count,
            branch: job.branch,
        }),
    }))
}

async fn refresh_allowed(user_id: UserId, ctx: &AppContext) -> bool {
    let subject = format!("refresh:user:{}", user_id.0);
    match rate_limiter::check(&ctx.rate_limits.refresh, &subject, &ctx.valkey).await {
        RateLimitDecision::Exceeded { retry_after_secs } => {
            tracing::info!(
                retry_after_secs,
                "refresh rate-limited; serving stored state"
            );
            false
        }
        RateLimitDecision::Allowed => true,
    }
}

/// `?refresh=1` marks a deliberate refresh and bypasses the sync throttle. Its
/// absence is the normal case — a page load or a poll, both happy with an
/// answer up to a window old.
///
/// A `String` and not a `bool`: axum's query deserializer accepts only the
/// literals `true` and `false`, so `Option<bool>` answers `400` to
/// `?refresh=1`. A read endpoint refusing to answer because a flag said `1`
/// is the wrong trade, so the parsing is done here and is forgiving.
#[derive(Debug, Deserialize)]
struct ListParams {
    refresh: Option<String>,
}

impl ListParams {
    /// `?refresh=1`, `?refresh=true`, and a bare `?refresh` all mean yes.
    /// Anything else — including `0` and `false` — means no.
    fn force(&self) -> bool {
        matches!(self.refresh.as_deref(), Some("1" | "true" | ""))
    }
}

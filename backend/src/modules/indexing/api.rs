// indexing/api.rs
//
// This is the ONLY public surface of this module.
// All Commands, Queries, and their handler functions live here.
// Handlers are thin — they delegate to application/ use cases.
//
// The module owns one question: what does the searchable copy of a repository
// look like, and how current is it. ADR-010 records how jobs run and how a
// re-index goes live.

use chrono::{DateTime, Utc};
use tokio::task::JoinHandle;

use crate::modules::indexing::application::commands::{index_repo, purge_installation_index};
use crate::modules::indexing::application::events::{on_repo_installed, on_repo_uninstalled};
use crate::modules::indexing::application::queries::{get_index_status, list_index_statuses};
use crate::modules::indexing::application::worker;
use crate::modules::installations::{RepoInstalledEvent, RepoUninstalledEvent};
use crate::{
    infrastructure::AppContext,
    shared_kernel::{
        error::AppError,
        types::{IndexJobId, InstallationId, RepoFullName, RepositoryId, UserId},
    },
};

// ─── Events ──────────────────────────────────────────────────────────────────

pub use crate::modules::indexing::domain::events::{IndexingFailedEvent, RepoIndexedEvent};

// ─── Subscriptions ───────────────────────────────────────────────────────────

/// A newly installed repository is queued for indexing; an uninstalled
/// installation has every index read through it purged, because what we hold
/// is private source code the App may no longer read.
pub async fn subscribe(ctx: &AppContext) -> Vec<JoinHandle<()>> {
    let events = ctx.events.clone();
    let installed = ctx.clone();
    let uninstalled = ctx.clone();

    vec![
        events
            .subscribe(move |event: RepoInstalledEvent| {
                on_repo_installed::run(event, installed.clone())
            })
            .await,
        events
            .subscribe(move |event: RepoUninstalledEvent| {
                on_repo_uninstalled::run(event, uninstalled.clone())
            })
            .await,
    ]
}

/// Starts the job workers (ADR-010 decision 5). `main.rs` drains the handles
/// with the event listeners; an aborted job is recovered by the stale sweep.
pub async fn run_workers(ctx: &AppContext) -> Vec<JoinHandle<()>> {
    worker::start(ctx.clone()).await
}

// ─── Commands ────────────────────────────────────────────────────────────────

// handle_index_repo──────────────────────────────────────────────────────────
/// Queues a full index of one repository.
///
/// **It performs no authorization.** The caller has established that the work
/// is permitted: the HTTP route checks the repository is one
/// `ListUserRepositoriesQuery` shows this user, and the install-time trigger
/// has no user to check (the same split ADR-009 makes for tokens).
///
/// Asking for a repository that already has a job queued or running returns
/// that job with `deduped: true` rather than starting a second one.
#[derive(Debug)]
pub struct IndexRepoCommand {
    pub repository_id: RepositoryId,
    pub installation_id: InstallationId,
    pub repo_full_name: RepoFullName,
    /// A branch to index. `None` is the repository's default branch.
    pub git_ref: Option<String>,
    /// `None` when indexing was triggered by an install, not a person.
    pub requested_by: Option<UserId>,
}

#[derive(Debug)]
pub struct IndexRepoResponse {
    pub job_id: IndexJobId,
    /// `queued` or `running`.
    pub status: &'static str,
    pub deduped: bool,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_index_repo(
    cmd: IndexRepoCommand,
    ctx: &AppContext,
) -> Result<IndexRepoResponse, AppError> {
    index_repo::run(cmd, &ctx.db).await
}

// handle_purge_installation_index────────────────────────────────────────────
/// Deletes every index read through an installation — rows and vectors — and
/// cancels its active jobs. Purging what is already gone is success.
#[derive(Debug)]
pub struct PurgeInstallationIndexCommand {
    pub installation_id: InstallationId,
}

#[derive(Debug)]
pub struct PurgeInstallationIndexResponse {
    pub repositories: u64,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_purge_installation_index(
    cmd: PurgeInstallationIndexCommand,
    ctx: &AppContext,
) -> Result<PurgeInstallationIndexResponse, AppError> {
    purge_installation_index::run(cmd, &ctx.db, &ctx.indexing).await
}

// ─── Queries ─────────────────────────────────────────────────────────────────

/// The latest job, with live progress where it is known.
#[derive(Debug)]
pub struct IndexJobSummary {
    pub id: IndexJobId,
    pub status: &'static str,
    /// `cloning`, `chunking`, `embedding` or `storing` while running.
    pub stage: Option<&'static str>,
    /// 0–100. Only `GetIndexStatusQuery` fills this; the list leaves it out
    /// rather than make one Valkey read per row.
    pub pct: Option<u8>,
}

/// `status` is one of `never_indexed`, `queued`, `indexing`, `indexed` or
/// `failed` — the strings the frontend's `IndexStatus` declares.
#[derive(Debug)]
pub struct IndexStatusResponse {
    pub repository_id: RepositoryId,
    pub status: &'static str,
    pub last_indexed_commit_sha: Option<String>,
    pub last_indexed_at: Option<DateTime<Utc>>,
    pub last_job: Option<IndexJobSummary>,
}

// handle_get_index_status────────────────────────────────────────────────────
/// One repository's index state. Like every query here it does no
/// authorization; the route checks the user may see the repository first.
#[derive(Debug)]
pub struct GetIndexStatusQuery {
    pub repository_id: RepositoryId,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_get_index_status(
    query: GetIndexStatusQuery,
    ctx: &AppContext,
) -> Result<IndexStatusResponse, AppError> {
    get_index_status::run(query, &ctx.db, &ctx.valkey).await
}

// handle_list_index_statuses─────────────────────────────────────────────────
/// Index state for many repositories in two queries — the dashboard's list.
/// Every id asked about gets a row, `never_indexed` when nothing is known.
#[derive(Debug)]
pub struct ListIndexStatusesQuery {
    pub repository_ids: Vec<RepositoryId>,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_list_index_statuses(
    query: ListIndexStatusesQuery,
    ctx: &AppContext,
) -> Result<Vec<IndexStatusResponse>, AppError> {
    list_index_statuses::run(query, &ctx.db).await
}

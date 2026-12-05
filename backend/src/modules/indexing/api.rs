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

use crate::modules::indexing::application::commands::{
    check_index_heads, index_repo, purge_installation_index, purge_repository_index,
    record_branch_head, set_auto_reindex,
};
use crate::modules::indexing::application::events::{
    on_installation_removed, on_installation_repo_removed, on_repo_installed,
};
use crate::modules::indexing::application::queries::{
    get_index_status, list_index_statuses, search_code,
};
use crate::modules::indexing::application::{freshness, worker};
use crate::modules::installations::{
    InstallationRemovedEvent, InstallationRepoRemovedEvent, RepoInstalledEvent,
};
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

/// A newly installed repository is queued for indexing. A removed
/// installation, or a repository removed from one, has its indexes purged,
/// because what we hold is private source code the App may no longer read.
pub async fn subscribe(ctx: &AppContext) -> Vec<JoinHandle<()>> {
    let events = ctx.events.clone();
    let installed = ctx.clone();
    let removed = ctx.clone();
    let repo_removed = ctx.clone();

    vec![
        events
            .subscribe(move |event: RepoInstalledEvent| {
                on_repo_installed::run(event, installed.clone())
            })
            .await,
        events
            .subscribe(move |event: InstallationRemovedEvent| {
                on_installation_removed::run(event, removed.clone())
            })
            .await,
        events
            .subscribe(move |event: InstallationRepoRemovedEvent| {
                on_installation_repo_removed::run(event, repo_removed.clone())
            })
            .await,
    ]
}

/// Starts the job workers (ADR-010 decision 5) and the branch-head sweep
/// (decision 6). `main.rs` drains the handles with the event listeners; an
/// aborted job is recovered by the stale sweep.
pub async fn run_workers(ctx: &AppContext) -> Vec<JoinHandle<()>> {
    let mut handles = worker::start(ctx.clone()).await;
    handles.push(tokio::spawn(freshness::sweep(ctx.clone())));
    handles
}

// ─── Commands ────────────────────────────────────────────────────────────────

// handle_index_repo──────────────────────────────────────────────────────────
/// Queues an index of one repository. The job writes every chunk of the
/// commit, copying the vector of each one the live index already embedded
/// (ADR-010 decision 4).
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
    pub branch: BranchChoice,
    /// `None` when indexing was triggered by an install, not a person.
    pub requested_by: Option<UserId>,
}

/// Which branch a job indexes. A repository has one live index, so indexing
/// another branch replaces it, and from then on the index follows that branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchChoice {
    /// The branch the live index follows; the default branch when there is
    /// no index yet. What a bare "re-index" means.
    Current,
    /// The default branch, whatever it is called when the job runs.
    Default,
    /// A branch by name. A name git would refuse is a `Validation` error, and
    /// so is one the repository has no branch by: it is checked with GitHub
    /// before queuing, so a typo is answered at once rather than as a failed
    /// job.
    Named(String),
}

#[derive(Debug)]
pub struct IndexRepoResponse {
    pub job_id: IndexJobId,
    /// `queued` or `running`.
    pub status: &'static str,
    pub deduped: bool,
    /// The branch the job indexes; `None` for the default branch. For a
    /// deduped request it is the running job's branch, which may not be the
    /// one asked for.
    pub branch: Option<String>,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_index_repo(
    cmd: IndexRepoCommand,
    ctx: &AppContext,
) -> Result<IndexRepoResponse, AppError> {
    index_repo::handle(cmd, ctx).await
}

// handle_set_auto_reindex───────────────────────────────────────────────────
/// Sets whether a repository's live index re-indexes itself when its branch
/// moves: once the branch has been quiet for a while, or has been ahead for
/// too long (ADR-010 decision 6). Off is the default.
///
/// **It performs no authorization**, like `IndexRepoCommand`. Turning it on
/// for a repository with no live index is a `Conflict`; there is nothing yet
/// to keep current. Turning it off is always success.
#[derive(Debug)]
pub struct SetAutoReindexCommand {
    pub repository_id: RepositoryId,
    pub enabled: bool,
}

#[derive(Debug)]
pub struct SetAutoReindexResponse {
    pub auto_reindex: bool,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_set_auto_reindex(
    cmd: SetAutoReindexCommand,
    ctx: &AppContext,
) -> Result<SetAutoReindexResponse, AppError> {
    set_auto_reindex::run(cmd, &ctx.db).await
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

// handle_purge_repository_index─────────────────────────────────────────────
/// Deletes one repository's index — row and vectors — and cancels its active
/// jobs, when the repository has left the installation it was read through.
/// Scoped to that installation, so an index rebuilt through another grant is
/// left alone. Purging what is already gone is success.
#[derive(Debug)]
pub struct PurgeRepositoryIndexCommand {
    pub repository_id: RepositoryId,
    pub installation_id: InstallationId,
}

#[derive(Debug)]
pub struct PurgeRepositoryIndexResponse {
    /// Whether a live index was removed.
    pub purged: bool,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_purge_repository_index(
    cmd: PurgeRepositoryIndexCommand,
    ctx: &AppContext,
) -> Result<PurgeRepositoryIndexResponse, AppError> {
    purge_repository_index::run(cmd, &ctx.db, &ctx.indexing).await
}

// handle_record_branch_head──────────────────────────────────────────────────
/// A branch moved: GitHub said so in a `push` delivery. Recorded only when the
/// live index was built from that branch, which makes the repository `stale`.
/// A repository with no index, or an index of another branch, is `tracked:
/// false` and changes nothing.
///
/// A push is a hint, not the truth: deliveries can be lost or arrive out of
/// order. One that does not start from the head we stored is recorded but left
/// unverified, and the head sweep reads the branch from GitHub within a minute
/// (ADR-010 decision 6).
#[derive(Debug)]
pub struct RecordBranchHeadCommand {
    pub repository_id: RepositoryId,
    /// The bare branch name, without `refs/heads/`.
    pub branch: String,
    pub is_default_branch: bool,
    /// Where the push says the branch was before it, when the delivery says.
    pub previous_head_sha: Option<String>,
    pub head_sha: String,
}

#[derive(Debug)]
pub struct RecordBranchHeadResponse {
    pub tracked: bool,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_record_branch_head(
    cmd: RecordBranchHeadCommand,
    ctx: &AppContext,
) -> Result<RecordBranchHeadResponse, AppError> {
    record_branch_head::run(cmd, &ctx.db).await
}

// handle_check_index_heads───────────────────────────────────────────────────
/// Asks GitHub where each repository's indexed branch is now, instead of
/// waiting for the sweep. One request per repository; no authorization, like
/// everything here — the caller checked the user may see them.
#[derive(Debug)]
pub struct CheckIndexHeadsCommand {
    pub repository_ids: Vec<RepositoryId>,
}

#[derive(Debug)]
pub struct CheckIndexHeadsResponse {
    pub checked: usize,
    /// Of those checked, how many have moved past their index.
    pub behind: usize,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_check_index_heads(
    cmd: CheckIndexHeadsCommand,
    ctx: &AppContext,
) -> Result<CheckIndexHeadsResponse, AppError> {
    check_index_heads::run(cmd, ctx).await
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
    /// Chunks stored, and how many of them kept the vector the replaced index
    /// had instead of being embedded again. Set once the job succeeds.
    pub chunk_count: Option<u32>,
    pub reused_count: Option<u32>,
    /// The branch the job indexes; `None` for the default branch.
    pub branch: Option<String>,
}

/// `status` is one of `never_indexed`, `queued`, `indexing`, `indexed`,
/// `stale` or `failed` — the strings the frontend's `IndexStatus` declares.
/// `stale` means the indexed branch has moved past `last_indexed_commit_sha`.
#[derive(Debug)]
pub struct IndexStatusResponse {
    pub repository_id: RepositoryId,
    pub status: &'static str,
    pub last_indexed_commit_sha: Option<String>,
    /// Where the indexed branch was last seen. Differs from the indexed commit
    /// exactly when `status` is `stale` (or a job is running).
    pub head_commit_sha: Option<String>,
    pub last_indexed_at: Option<DateTime<Utc>>,
    /// Whether the live index re-indexes itself when its branch moves.
    pub auto_reindex: bool,
    /// The branch the live index follows; `None` for the default branch, or
    /// when there is no index.
    pub branch: Option<String>,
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

// handle_search_code─────────────────────────────────────────────────────────
/// The chunks of code most relevant to `text`, across the live index of each
/// repository asked about.
///
/// **It performs no authorization**, like every query here: the caller has
/// checked the user may read each repository. A repository without a live
/// index is listed in `unindexed` instead of failing the search.
#[derive(Debug)]
pub struct SearchCodeQuery {
    pub repository_ids: Vec<RepositoryId>,
    pub text: String,
    /// Clamped to 1–50.
    pub limit: usize,
}

/// One chunk, with the commit it was read at so a citation can link to the
/// exact lines.
#[derive(Debug, Clone)]
pub struct CodeMatchResponse {
    pub repository_id: RepositoryId,
    pub commit_sha: String,
    pub path: String,
    pub language: String,
    pub start_line: u32,
    pub end_line: u32,
    pub text: String,
    /// Cosine similarity; higher is closer.
    pub score: f32,
}

#[derive(Debug)]
pub struct SearchCodeResponse {
    /// Best first.
    pub matches: Vec<CodeMatchResponse>,
    pub unindexed: Vec<RepositoryId>,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_search_code(
    query: SearchCodeQuery,
    ctx: &AppContext,
) -> Result<SearchCodeResponse, AppError> {
    search_code::run(query, &ctx.db, &ctx.indexing).await
}

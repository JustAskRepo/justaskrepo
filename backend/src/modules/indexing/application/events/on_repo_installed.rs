use crate::{
    infrastructure::AppContext,
    modules::indexing::api::{BranchChoice, IndexRepoCommand},
    modules::installations::RepoInstalledEvent,
    shared_kernel::error::AppError,
};

use crate::modules::indexing::application::commands::index_repo;

/// A repository became readable, so index it without waiting to be asked. The
/// user who just installed the App arrives at a dashboard already working.
///
/// Idempotent by construction: a second event for the same repository meets
/// the job the first one queued and is deduplicated (ADR-010 decision 2).
#[tracing::instrument(skip_all, fields(repository_id = event.repository_id.0), err)]
pub(crate) async fn run(event: RepoInstalledEvent, ctx: AppContext) -> Result<(), AppError> {
    index_repo::run(
        IndexRepoCommand {
            repository_id: event.repository_id,
            installation_id: event.installation_id,
            repo_full_name: event.repo_full_name,
            branch: BranchChoice::Default,
            requested_by: None,
        },
        &ctx.db,
    )
    .await
    .map(|_| ())
}

use crate::{
    infrastructure::AppContext, modules::indexing::api::PurgeRepositoryIndexCommand,
    modules::installations::InstallationRepoRemovedEvent, shared_kernel::error::AppError,
};

use crate::modules::indexing::application::commands::purge_repository_index;

/// The App can no longer read this repository, so its index goes, and the
/// head sweep stops asking GitHub about it.
#[tracing::instrument(skip_all, fields(repository_id = event.repository_id.0), err)]
pub(crate) async fn run(
    event: InstallationRepoRemovedEvent,
    ctx: AppContext,
) -> Result<(), AppError> {
    purge_repository_index::run(
        PurgeRepositoryIndexCommand {
            repository_id: event.repository_id,
            installation_id: event.installation_id,
        },
        &ctx.db,
        &ctx.indexing,
    )
    .await
    .map(|_| ())
}

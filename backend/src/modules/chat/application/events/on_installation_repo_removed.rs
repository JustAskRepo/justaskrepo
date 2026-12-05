use crate::modules::chat::infrastructure::conversation_repository;
use crate::{
    infrastructure::AppContext, modules::installations::InstallationRepoRemovedEvent,
    shared_kernel::error::AppError,
};

/// Nobody can read the repository through that installation any more, so no
/// conversation that read it that way may keep quoting it.
#[tracing::instrument(skip_all, fields(repository_id = event.repository_id.0), err)]
pub(crate) async fn run(
    event: InstallationRepoRemovedEvent,
    ctx: AppContext,
) -> Result<(), AppError> {
    let deleted = conversation_repository::delete_for_repository(
        event.installation_id,
        event.repository_id,
        &ctx.db,
    )
    .await?;
    tracing::info!(deleted, "purged conversations about a removed repository");
    Ok(())
}

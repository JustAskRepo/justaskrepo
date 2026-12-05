use crate::modules::chat::infrastructure::conversation_repository;
use crate::{
    infrastructure::AppContext, modules::installations::InstallationRemovedEvent,
    shared_kernel::error::AppError,
};

/// Answers quote the code they were drawn from, so every conversation that read
/// through a removed installation goes, whoever asked it.
#[tracing::instrument(skip_all, fields(installation_id = event.installation_id.0), err)]
pub(crate) async fn run(event: InstallationRemovedEvent, ctx: AppContext) -> Result<(), AppError> {
    let deleted =
        conversation_repository::delete_for_installation(event.installation_id, &ctx.db).await?;
    tracing::info!(deleted, "purged conversations after an uninstall");
    Ok(())
}

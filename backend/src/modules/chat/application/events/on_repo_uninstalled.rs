use crate::modules::chat::infrastructure::conversation_repository;
use crate::{
    infrastructure::AppContext, modules::installations::RepoUninstalledEvent,
    shared_kernel::error::AppError,
};

/// Answers quote the code they were drawn from, so conversations about an
/// installation's repositories go when the user loses access to it. The event
/// is per user, and so is the purge: an organization uninstall arrives once
/// for each member, and each member's conversations are theirs alone.
#[tracing::instrument(skip_all, fields(installation_id = event.installation_id.0, user_id = event.user_id.0), err)]
pub(crate) async fn run(event: RepoUninstalledEvent, ctx: AppContext) -> Result<(), AppError> {
    let deleted = conversation_repository::delete_for_installation(
        event.user_id,
        event.installation_id,
        &ctx.db,
    )
    .await?;
    tracing::info!(deleted, "purged conversations after uninstall");
    Ok(())
}

use crate::modules::chat::infrastructure::conversation_repository;
use crate::{
    infrastructure::AppContext, modules::installations::RepoAccessRevokedEvent,
    shared_kernel::error::AppError,
};

/// One user lost sight of a repository that is still installed. Only their
/// conversations about it go; other members still read it.
#[tracing::instrument(skip_all, fields(user_id = event.user_id.0, repository_id = event.repository_id.0), err)]
pub(crate) async fn run(event: RepoAccessRevokedEvent, ctx: AppContext) -> Result<(), AppError> {
    let deleted = conversation_repository::delete_for_user_repository(
        event.user_id,
        event.repository_id,
        &ctx.db,
    )
    .await?;
    tracing::info!(deleted, "purged conversations after access was revoked");
    Ok(())
}

use crate::{
    infrastructure::AppContext, modules::indexing::api::PurgeInstallationIndexCommand,
    modules::installations::RepoUninstalledEvent, shared_kernel::error::AppError,
};

use crate::modules::indexing::application::commands::purge_installation_index;

/// The App lost access, so the copy of the code we hold goes too.
///
/// `installations` publishes one of these per affected user, so an
/// organization uninstall arrives several times. Purging is idempotent, and
/// the repeats find nothing left to delete.
#[tracing::instrument(skip_all, fields(installation_id = event.installation_id.0), err)]
pub(crate) async fn run(event: RepoUninstalledEvent, ctx: AppContext) -> Result<(), AppError> {
    purge_installation_index::run(
        PurgeInstallationIndexCommand {
            installation_id: event.installation_id,
        },
        &ctx.db,
        &ctx.indexing,
    )
    .await
    .map(|_| ())
}

use crate::{
    infrastructure::AppContext, modules::indexing::api::PurgeInstallationIndexCommand,
    modules::installations::InstallationRemovedEvent, shared_kernel::error::AppError,
};

use crate::modules::indexing::application::commands::purge_installation_index;

/// The App lost access, so the copy of the code we hold goes too. Arrives once
/// per removal, whether or not anyone had signed in through the installation.
#[tracing::instrument(skip_all, fields(installation_id = event.installation_id.0), err)]
pub(crate) async fn run(event: InstallationRemovedEvent, ctx: AppContext) -> Result<(), AppError> {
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

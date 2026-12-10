use sqlx::PgPool;

use crate::{
    infrastructure::context::IndexingContext,
    modules::indexing::api::{PurgeInstallationIndexCommand, PurgeInstallationIndexResponse},
    shared_kernel::error::AppError,
};

use crate::modules::indexing::infrastructure::{job_repository, vector_store};

/// Rows first, then vectors. Once the rows are gone retrieval has no live
/// generation to filter on, so the code is unreachable even if the vector
/// delete fails — and that failure is returned, so the bus logs it.
#[tracing::instrument(skip_all, fields(installation_id = cmd.installation_id.0), err)]
pub(crate) async fn run(
    cmd: PurgeInstallationIndexCommand,
    db: &PgPool,
    indexing: &IndexingContext,
) -> Result<PurgeInstallationIndexResponse, AppError> {
    let repositories = job_repository::purge_installation(cmd.installation_id, db).await?;
    vector_store::delete_installation(&indexing.qdrant, &indexing.collection, cmd.installation_id)
        .await?;

    tracing::info!(
        repositories,
        "purged indexes for an uninstalled installation"
    );
    Ok(PurgeInstallationIndexResponse { repositories })
}

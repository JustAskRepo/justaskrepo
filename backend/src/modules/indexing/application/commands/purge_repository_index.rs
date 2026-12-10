use sqlx::PgPool;

use crate::{
    infrastructure::context::IndexingContext,
    modules::indexing::api::{PurgeRepositoryIndexCommand, PurgeRepositoryIndexResponse},
    shared_kernel::error::AppError,
};

use crate::modules::indexing::infrastructure::{job_repository, vector_store};

/// Rows first, then vectors, for the reason `purge_installation_index` gives:
/// without the row there is no live generation to search.
#[tracing::instrument(skip_all, fields(repository_id = cmd.repository_id.0), err)]
pub(crate) async fn run(
    cmd: PurgeRepositoryIndexCommand,
    db: &PgPool,
    indexing: &IndexingContext,
) -> Result<PurgeRepositoryIndexResponse, AppError> {
    let purged =
        job_repository::purge_repository(cmd.repository_id, cmd.installation_id, db).await?;
    vector_store::delete_repository(
        &indexing.qdrant,
        &indexing.collection,
        cmd.repository_id,
        cmd.installation_id,
    )
    .await?;

    tracing::info!(
        purged,
        "purged the index of a repository removed from its installation"
    );
    Ok(PurgeRepositoryIndexResponse { purged })
}

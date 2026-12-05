use sqlx::PgPool;

use crate::modules::indexing::api::{SetAutoReindexCommand, SetAutoReindexResponse};
use crate::modules::indexing::infrastructure::job_repository;
use crate::shared_kernel::error::AppError;

#[tracing::instrument(skip_all, fields(repository_id = cmd.repository_id.0, enabled = cmd.enabled), err)]
pub(crate) async fn run(
    cmd: SetAutoReindexCommand,
    db: &PgPool,
) -> Result<SetAutoReindexResponse, AppError> {
    let stored = job_repository::set_auto_reindex(cmd.repository_id, cmd.enabled, db).await?;
    if cmd.enabled && !stored {
        return Err(AppError::Conflict("index this repository first".to_owned()));
    }
    tracing::info!("automatic re-indexing set");
    Ok(SetAutoReindexResponse {
        auto_reindex: cmd.enabled,
    })
}

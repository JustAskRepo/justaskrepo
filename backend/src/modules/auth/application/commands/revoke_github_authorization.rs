use sqlx::PgPool;

use crate::{
    infrastructure::event_bus::EventBus,
    modules::auth::api::{
        RevokeAllSessionsCommand, RevokeGithubAuthorizationCommand,
        RevokeGithubAuthorizationResponse,
    },
    shared_kernel::error::AppError,
};

use crate::modules::auth::application::commands::revoke_all_sessions;
use crate::modules::auth::infrastructure::user_repository;

/// The user withdrew this App's authorization on GitHub. Signing in is what
/// that authorization granted, so every session it produced ends with it.
#[tracing::instrument(skip_all, fields(github_id = cmd.github_id.0), err)]
pub(crate) async fn run(
    cmd: RevokeGithubAuthorizationCommand,
    valkey: deadpool_redis::Pool,
    db: PgPool,
    events: EventBus,
) -> Result<RevokeGithubAuthorizationResponse, AppError> {
    let Some(user_id) = user_repository::find_user_id_by_github_id(cmd.github_id, &db).await?
    else {
        return Ok(RevokeGithubAuthorizationResponse { known_user: false });
    };

    revoke_all_sessions::run(RevokeAllSessionsCommand { user_id }, valkey, events).await?;
    Ok(RevokeGithubAuthorizationResponse { known_user: true })
}

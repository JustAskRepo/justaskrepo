use sqlx::PgPool;

use crate::modules::chat::api::{RetryReplyCommand, RetryReplyResponse};
use crate::modules::chat::infrastructure::conversation_repository;
use crate::shared_kernel::error::AppError;

pub(crate) async fn run(
    cmd: RetryReplyCommand,
    db: &PgPool,
) -> Result<RetryReplyResponse, AppError> {
    if let Some(reply_id) =
        conversation_repository::retry_last_reply(cmd.user_id, cmd.conversation_id, db).await?
    {
        return Ok(RetryReplyResponse { reply_id });
    }
    match conversation_repository::find_conversation(cmd.user_id, cmd.conversation_id, db).await? {
        None => Err(AppError::NotFound {
            resource: "conversation",
        }),
        Some(_) => Err(AppError::Conflict(
            "only the last answer can be tried again, and only once it has failed".to_owned(),
        )),
    }
}

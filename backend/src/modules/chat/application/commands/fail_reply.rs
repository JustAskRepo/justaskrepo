use sqlx::PgPool;

use crate::modules::chat::api::FailReplyCommand;
use crate::modules::chat::infrastructure::conversation_repository;
use crate::shared_kernel::error::AppError;

pub(crate) async fn run(cmd: FailReplyCommand, db: &PgPool) -> Result<(), AppError> {
    if conversation_repository::find_reply(cmd.user_id, cmd.reply_id, db)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound { resource: "reply" });
    }
    conversation_repository::fail_reply(cmd.reply_id, &cmd.reason, "", &[], db).await
}

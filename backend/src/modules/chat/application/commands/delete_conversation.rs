use sqlx::PgPool;

use crate::modules::chat::api::DeleteConversationCommand;
use crate::modules::chat::infrastructure::conversation_repository;
use crate::shared_kernel::error::AppError;

pub(crate) async fn run(cmd: DeleteConversationCommand, db: &PgPool) -> Result<(), AppError> {
    if conversation_repository::delete_conversation(cmd.user_id, cmd.conversation_id, db).await? {
        Ok(())
    } else {
        Err(AppError::NotFound {
            resource: "conversation",
        })
    }
}

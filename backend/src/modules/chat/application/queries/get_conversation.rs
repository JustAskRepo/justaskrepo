use sqlx::PgPool;

use crate::modules::chat::api::{ConversationResponse, GetConversationQuery, MessageResponse};
use crate::modules::chat::application::queries::citation_response;
use crate::modules::chat::infrastructure::conversation_repository;
use crate::shared_kernel::error::AppError;

pub(crate) async fn run(
    query: GetConversationQuery,
    db: &PgPool,
) -> Result<ConversationResponse, AppError> {
    let (title, updated_at) =
        conversation_repository::find_conversation(query.user_id, query.conversation_id, db)
            .await?
            .ok_or(AppError::NotFound {
                resource: "conversation",
            })?;

    let (repositories, messages) = tokio::try_join!(
        conversation_repository::repositories(query.conversation_id, db),
        conversation_repository::messages(query.conversation_id, None, db),
    )?;

    Ok(ConversationResponse {
        id: query.conversation_id,
        title,
        repositories,
        updated_at,
        messages: messages
            .into_iter()
            .map(|m| MessageResponse {
                id: m.id,
                role: m.role.as_str(),
                content: m.content,
                status: m.status.as_str(),
                citations: m.citations.into_iter().map(citation_response).collect(),
                error: m.error,
                created_at: m.created_at,
            })
            .collect(),
    })
}

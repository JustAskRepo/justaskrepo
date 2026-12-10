use sqlx::PgPool;

use crate::modules::chat::api::{ConversationSummaryResponse, ListConversationsQuery};
use crate::modules::chat::infrastructure::conversation_repository;
use crate::shared_kernel::error::AppError;

pub(crate) async fn run(
    query: ListConversationsQuery,
    db: &PgPool,
) -> Result<Vec<ConversationSummaryResponse>, AppError> {
    let limit = query.limit.clamp(1, 100);
    Ok(
        conversation_repository::list_conversations(query.user_id, limit, db)
            .await?
            .into_iter()
            .map(|c| ConversationSummaryResponse {
                id: c.id,
                title: c.title,
                repositories: c.repositories,
                updated_at: c.updated_at,
            })
            .collect(),
    )
}

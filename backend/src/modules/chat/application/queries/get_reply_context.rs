use sqlx::PgPool;

use crate::modules::chat::api::{GetReplyContextQuery, ReplyContextResponse};
use crate::modules::chat::domain::conversation::{MessageStatus, Role};
use crate::modules::chat::domain::prompt::retrieval_text;
use crate::modules::chat::infrastructure::conversation_repository;
use crate::shared_kernel::error::AppError;

pub(crate) async fn run(
    query: GetReplyContextQuery,
    db: &PgPool,
) -> Result<ReplyContextResponse, AppError> {
    let reply = conversation_repository::find_reply(query.user_id, query.reply_id, db)
        .await?
        .ok_or(AppError::NotFound { resource: "reply" })?;

    let needs_sources = reply.status == MessageStatus::Pending;
    let (repositories, earlier) = tokio::try_join!(
        conversation_repository::repositories(reply.conversation_id, db),
        conversation_repository::messages(reply.conversation_id, Some(query.reply_id), db),
    )?;

    let mut questions = earlier
        .iter()
        .rev()
        .filter(|m| m.role == Role::User)
        .map(|m| m.content.as_str());
    let question = questions.next().unwrap_or_default();

    Ok(ReplyContextResponse {
        conversation_id: reply.conversation_id,
        needs_sources,
        search_text: retrieval_text(question, questions.next()),
        repositories,
    })
}

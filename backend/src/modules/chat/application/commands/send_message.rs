use chrono::Utc;

use crate::infrastructure::AppContext;
use crate::modules::chat::api::{SendMessageCommand, SendMessageResponse};
use crate::modules::chat::domain::conversation::{MAX_REPOSITORIES, first_of_each, title_from};
use crate::modules::chat::domain::events::ConversationCreatedEvent;
use crate::modules::chat::infrastructure::conversation_repository;
use crate::shared_kernel::error::AppError;

pub(crate) async fn run(
    cmd: SendMessageCommand,
    ctx: &AppContext,
) -> Result<SendMessageResponse, AppError> {
    let question = cmd.content.trim();
    if question.is_empty() {
        return Err(AppError::Validation("the question is empty".to_owned()));
    }
    if question.chars().count() > ctx.chat.max_question_chars {
        return Err(AppError::Validation(format!(
            "questions are limited to {} characters",
            ctx.chat.max_question_chars
        )));
    }

    if let Some(conversation_id) = cmd.conversation_id {
        let exchange = conversation_repository::append_question(
            cmd.user_id,
            conversation_id,
            question,
            &ctx.db,
        )
        .await?;
        return Ok(SendMessageResponse {
            conversation_id: exchange.conversation_id,
            message_id: exchange.message_id,
            reply_id: exchange.reply_id,
            created_conversation: false,
        });
    }

    let repositories = first_of_each(cmd.repositories, |r| r.repository_id);
    if repositories.is_empty() {
        return Err(AppError::Validation(
            "pick at least one repository to ask about".to_owned(),
        ));
    }
    if repositories.len() > MAX_REPOSITORIES {
        return Err(AppError::Validation(format!(
            "a conversation can cover at most {MAX_REPOSITORIES} repositories"
        )));
    }

    let exchange = conversation_repository::create_conversation(
        cmd.user_id,
        &title_from(question),
        &repositories,
        question,
        &ctx.db,
    )
    .await?;

    ctx.events
        .publish(ConversationCreatedEvent::new(
            exchange.conversation_id,
            cmd.user_id,
            Utc::now(),
        ))
        .await;

    Ok(SendMessageResponse {
        conversation_id: exchange.conversation_id,
        message_id: exchange.message_id,
        reply_id: exchange.reply_id,
        created_conversation: true,
    })
}

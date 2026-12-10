use sqlx::PgPool;

use crate::infrastructure::context::ChatContext;
use crate::modules::chat::api::{GetPromptIntentQuery, PromptIntentResponse};
use crate::modules::chat::domain::intent::{
    ConversationRef, PromptIntent, ROUTER_INSTRUCTION, RepoRef, Situation, context_text, resolve,
};
use crate::modules::chat::infrastructure::{
    conversation_repository, gemini_client::Generator, router_tools,
};
use crate::shared_kernel::error::AppError;

/// How many recent conversations the router can name.
const RECENT_CONVERSATIONS: i64 = 15;

pub(crate) async fn run(
    query: GetPromptIntentQuery,
    db: &PgPool,
    chat: &ChatContext,
) -> Result<PromptIntentResponse, AppError> {
    let prompt = query.prompt.trim();
    if prompt.is_empty() || prompt.chars().count() > chat.max_question_chars {
        return Err(AppError::Validation(
            "the prompt is empty or too long".to_owned(),
        ));
    }

    let repos: Vec<RepoRef> = query
        .repositories
        .into_iter()
        .map(|r| RepoRef {
            id: r.repository_id,
            full_name: r.full_name.0,
            status: r.status,
        })
        .collect();
    let conversations: Vec<ConversationRef> =
        conversation_repository::list_conversations(query.user_id, RECENT_CONVERSATIONS, db)
            .await?
            .into_iter()
            .map(|c| ConversationRef {
                id: c.id,
                title: c.title,
            })
            .collect();
    let situation = Situation {
        repos: &repos,
        focused: query.focused_repository_id,
        conversations: &conversations,
        open_conversation: query.open_conversation_id,
    };

    let generator = Generator {
        http: &chat.http,
        api_key: &chat.gemini_api_key,
        model: &chat.model,
        thinking_level: None,
    };
    let (tool, args) = generator
        .call_tool(
            ROUTER_INSTRUCTION,
            &context_text(prompt, situation),
            router_tools::declarations(),
        )
        .await?;

    Ok(match resolve(&tool, &args, prompt, situation) {
        PromptIntent::List { filter } => PromptIntentResponse::List { filter },
        PromptIntent::Status { repository_ids } => PromptIntentResponse::Status { repository_ids },
        PromptIntent::Index {
            repository_ids,
            branch,
        } => PromptIntentResponse::Index {
            repository_ids,
            branch,
        },
        PromptIntent::SetAutoReindex {
            repository_ids,
            enabled,
        } => PromptIntentResponse::SetAutoReindex {
            repository_ids,
            enabled,
        },
        PromptIntent::Install { repository } => PromptIntentResponse::Install { repository },
        PromptIntent::Refresh => PromptIntentResponse::Refresh,
        PromptIntent::Ask {
            repository_ids,
            question,
        } => PromptIntentResponse::Ask {
            repository_ids,
            question,
        },
        PromptIntent::NewChat => PromptIntentResponse::NewChat,
        PromptIntent::History => PromptIntentResponse::History,
        PromptIntent::OpenConversation { id } => PromptIntentResponse::OpenConversation {
            conversation_id: id,
        },
        PromptIntent::DeleteConversation { id } => PromptIntentResponse::DeleteConversation {
            conversation_id: id,
        },
        PromptIntent::Reply { text } => PromptIntentResponse::Reply { text },
        PromptIntent::RetryAnswer { id } => PromptIntentResponse::RetryAnswer {
            conversation_id: id,
        },
        PromptIntent::SignOut { everywhere } => PromptIntentResponse::SignOut { everywhere },
    })
}

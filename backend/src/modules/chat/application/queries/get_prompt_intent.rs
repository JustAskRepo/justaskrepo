use crate::infrastructure::context::ChatContext;
use crate::modules::chat::api::{GetPromptIntentQuery, PromptIntentResponse};
use crate::modules::chat::domain::intent::{
    PromptIntent, ROUTER_INSTRUCTION, RepoRef, context_text, resolve,
};
use crate::modules::chat::infrastructure::{gemini_client::Generator, router_tools};
use crate::shared_kernel::error::AppError;

pub(crate) async fn run(
    query: GetPromptIntentQuery,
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

    let generator = Generator {
        http: &chat.http,
        api_key: &chat.gemini_api_key,
        model: &chat.model,
        thinking_level: None,
    };
    let (tool, args) = generator
        .call_tool(
            ROUTER_INSTRUCTION,
            &context_text(
                prompt,
                &repos,
                query.focused_repository_id,
                query.in_conversation,
            ),
            router_tools::declarations(),
        )
        .await?;

    Ok(
        match resolve(&tool, &args, prompt, &repos, query.focused_repository_id) {
            PromptIntent::List { filter } => PromptIntentResponse::List { filter },
            PromptIntent::Status { repository_ids } => {
                PromptIntentResponse::Status { repository_ids }
            }
            PromptIntent::Index { repository_ids } => {
                PromptIntentResponse::Index { repository_ids }
            }
            PromptIntent::Install => PromptIntentResponse::Install,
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
            PromptIntent::Reply { text } => PromptIntentResponse::Reply { text },
        },
    )
}

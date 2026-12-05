use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderName, StatusCode, header},
    response::{
        IntoResponse,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio_stream::{StreamExt, wrappers::UnboundedReceiverStream};
use uuid::Uuid;

use crate::{
    infrastructure::{
        AppContext,
        http::middleware::CurrentUser,
        rate_limiter::{self, RateLimitDecision},
    },
    modules::chat::{
        CitationResponse, ConversationRepository, DeleteConversationCommand, FailReplyCommand,
        GetConversationQuery, GetPromptIntentQuery, GetReplyContextQuery, IntentRepository,
        ListConversationsQuery, PromptIntentResponse, ReplyContextResponse, ReplyEvent,
        ReplySource, RetryReplyCommand, SendMessageCommand, StreamReplyCommand,
        handle_delete_conversation, handle_fail_reply, handle_get_conversation,
        handle_get_prompt_intent, handle_get_reply_context, handle_list_conversations,
        handle_retry_reply, handle_send_message, handle_stream_reply,
    },
    modules::indexing::{
        ListIndexStatusesQuery, SearchCodeQuery, handle_list_index_statuses, handle_search_code,
    },
    modules::installations::{
        GetInstallLinkQuery, InstallProblem, ListUserRepositoriesQuery, handle_get_install_link,
        handle_list_user_repositories,
    },
    shared_kernel::{
        error::AppError,
        types::{ConversationId, MessageId, RepoFullName, RepositoryId, UserId},
    },
};

/// Mounted behind `require_session`. Asking is a `POST` (so the session
/// layer's Origin check covers it); the answer is an SSE `GET` on the reply it
/// created (ADR-008 §7, ADR-011 decision 2).
pub fn protected_routes() -> Router<AppContext> {
    Router::new()
        .route("/chat/intents", post(prompt_intent))
        .route("/chat/messages", post(send_message))
        .route("/chat/messages/{id}/stream", get(stream_reply))
        .route("/chat/conversations", get(list_conversations))
        .route("/chat/conversations/{id}/retry", post(retry_reply))
        .route(
            "/chat/conversations/{id}",
            get(get_conversation).delete(delete_conversation),
        )
}

#[derive(Debug, Deserialize)]
struct IntentBody {
    prompt: String,
    focused_repository_id: Option<String>,
    conversation_id: Option<String>,
}

/// The frontend's `Intent`, with ids as strings like everywhere else.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum IntentFrame {
    List {
        filter: &'static str,
    },
    Status {
        repository_ids: Vec<String>,
    },
    Index {
        repository_ids: Vec<String>,
        branch: Option<String>,
    },
    SetAutoReindex {
        repository_ids: Vec<String>,
        enabled: bool,
    },
    /// `repository` is `owner/name` when one was named; `problem` says why
    /// GitHub will not install the App there, when that is known.
    Install {
        repository: Option<String>,
        problem: Option<InstallProblemFrame>,
    },
    Refresh,
    Ask {
        repository_ids: Vec<String>,
        question: String,
    },
    NewChat,
    History,
    OpenConversation {
        conversation_id: String,
    },
    DeleteConversation {
        conversation_id: Option<String>,
    },
    Reply {
        text: String,
    },
    RetryAnswer {
        conversation_id: String,
    },
    SignOut {
        everywhere: bool,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
enum InstallProblemFrame {
    NotARepository,
    AccountNotFound,
    AppPrivate { app_owner: String },
}

impl From<InstallProblem> for InstallProblemFrame {
    fn from(problem: InstallProblem) -> Self {
        match problem {
            InstallProblem::NotARepository => Self::NotARepository,
            InstallProblem::AccountNotFound => Self::AccountNotFound,
            InstallProblem::AppPrivate { app_owner } => Self::AppPrivate { app_owner },
        }
    }
}

impl From<PromptIntentResponse> for IntentFrame {
    fn from(intent: PromptIntentResponse) -> Self {
        let ids = |ids: Vec<RepositoryId>| ids.into_iter().map(|id| id.0.to_string()).collect();
        match intent {
            PromptIntentResponse::List { filter } => Self::List { filter },
            PromptIntentResponse::Status { repository_ids } => Self::Status {
                repository_ids: ids(repository_ids),
            },
            PromptIntentResponse::Index {
                repository_ids,
                branch,
            } => Self::Index {
                repository_ids: ids(repository_ids),
                branch,
            },
            PromptIntentResponse::SetAutoReindex {
                repository_ids,
                enabled,
            } => Self::SetAutoReindex {
                repository_ids: ids(repository_ids),
                enabled,
            },
            PromptIntentResponse::Install { .. } => Self::Install {
                repository: None,
                problem: None,
            },
            PromptIntentResponse::Refresh => Self::Refresh,
            PromptIntentResponse::Ask {
                repository_ids,
                question,
            } => Self::Ask {
                repository_ids: ids(repository_ids),
                question,
            },
            PromptIntentResponse::NewChat => Self::NewChat,
            PromptIntentResponse::History => Self::History,
            PromptIntentResponse::OpenConversation { conversation_id } => Self::OpenConversation {
                conversation_id: conversation_id.to_string(),
            },
            PromptIntentResponse::DeleteConversation { conversation_id } => {
                Self::DeleteConversation {
                    conversation_id: conversation_id.map(|id| id.to_string()),
                }
            }
            PromptIntentResponse::Reply { text } => Self::Reply { text },
            PromptIntentResponse::RetryAnswer { conversation_id } => Self::RetryAnswer {
                conversation_id: conversation_id.to_string(),
            },
            PromptIntentResponse::SignOut { everywhere } => Self::SignOut { everywhere },
        }
    }
}

/// Reads what a prompt asks for (ADR-012). The repositories the router may
/// name are exactly the ones `installations` shows this user, each with its
/// status from `indexing`.
async fn prompt_intent(
    State(ctx): State<AppContext>,
    user: CurrentUser,
    Json(body): Json<IntentBody>,
) -> Result<Json<IntentFrame>, AppError> {
    let subject = format!("intent:user:{}", user.user_id.0);
    if let RateLimitDecision::Exceeded { retry_after_secs } =
        rate_limiter::check(&ctx.rate_limits.chat, &subject, &ctx.valkey).await
    {
        return Err(AppError::RateLimited { retry_after_secs });
    }

    let visible = handle_list_user_repositories(
        ListUserRepositoriesQuery {
            user_id: user.user_id,
        },
        &ctx,
    )
    .await?;
    let mut statuses: HashMap<RepositoryId, &'static str> = handle_list_index_statuses(
        ListIndexStatusesQuery {
            repository_ids: visible.iter().map(|r| r.repository_id).collect(),
        },
        &ctx,
    )
    .await?
    .into_iter()
    .map(|s| (s.repository_id, s.status))
    .collect();

    let repositories: Vec<IntentRepository> = visible
        .into_iter()
        .map(|r| IntentRepository {
            status: statuses
                .remove(&r.repository_id)
                .unwrap_or("never_indexed")
                .to_owned(),
            repository_id: r.repository_id,
            full_name: r.full_name,
        })
        .collect();
    let focused_repository_id = body
        .focused_repository_id
        .and_then(|raw| raw.parse::<i64>().ok())
        .map(RepositoryId)
        .filter(|id| repositories.iter().any(|r| r.repository_id == *id));

    let intent = handle_get_prompt_intent(
        GetPromptIntentQuery {
            user_id: user.user_id,
            prompt: body.prompt,
            repositories,
            focused_repository_id,
            open_conversation_id: body
                .conversation_id
                .and_then(|raw| raw.parse::<Uuid>().ok())
                .map(ConversationId),
        },
        &ctx,
    )
    .await?;
    // A repository the user named is resolved by `installations`, which knows
    // where the App can be installed; `chat` only passed on what was written.
    let frame = match intent {
        PromptIntentResponse::Install {
            repository: Some(named),
        } => {
            let link =
                handle_get_install_link(GetInstallLinkQuery { repository: named }, &ctx).await?;
            IntentFrame::Install {
                repository: link.repository.map(|r| r.0),
                problem: link.problem.map(InstallProblemFrame::from),
            }
        }
        other => IntentFrame::from(other),
    };
    Ok(Json(frame))
}

#[derive(Debug, Deserialize)]
struct SendMessageBody {
    conversation_id: Option<Uuid>,
    #[serde(default)]
    repository_ids: Vec<String>,
    content: String,
}

#[derive(Debug, Serialize)]
struct SentMessage {
    conversation_id: String,
    message_id: String,
    reply_id: String,
    stream_url: String,
}

/// Stores the question. Retrieval and generation wait for the stream request,
/// so this answers at once and the client can open the stream straight away.
async fn send_message(
    State(ctx): State<AppContext>,
    user: CurrentUser,
    Json(body): Json<SendMessageBody>,
) -> Result<(StatusCode, Json<SentMessage>), AppError> {
    let subject = format!("user:{}", user.user_id.0);
    if let RateLimitDecision::Exceeded { retry_after_secs } =
        rate_limiter::check(&ctx.rate_limits.chat, &subject, &ctx.valkey).await
    {
        return Err(AppError::RateLimited { retry_after_secs });
    }

    let repositories = if body.conversation_id.is_some() {
        Vec::new()
    } else {
        visible_repositories(&ctx, user.user_id, &body.repository_ids).await?
    };

    let sent = handle_send_message(
        SendMessageCommand {
            user_id: user.user_id,
            conversation_id: body.conversation_id.map(ConversationId),
            repositories,
            content: body.content,
        },
        &ctx,
    )
    .await?;

    Ok((
        StatusCode::ACCEPTED,
        Json(SentMessage {
            conversation_id: sent.conversation_id.to_string(),
            message_id: sent.message_id.to_string(),
            stream_url: format!("/api/chat/messages/{}/stream", sent.reply_id),
            reply_id: sent.reply_id.to_string(),
        }),
    ))
}

#[derive(Debug, Serialize)]
struct RetriedReply {
    reply_id: String,
    stream_url: String,
}

/// Sets a failed last answer up to be written again; the client streams it
/// from `stream_url` as it would a new one. Counts against the same limit as
/// asking, since it costs the same.
async fn retry_reply(
    State(ctx): State<AppContext>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<RetriedReply>), AppError> {
    let subject = format!("user:{}", user.user_id.0);
    if let RateLimitDecision::Exceeded { retry_after_secs } =
        rate_limiter::check(&ctx.rate_limits.chat, &subject, &ctx.valkey).await
    {
        return Err(AppError::RateLimited { retry_after_secs });
    }

    let retried = handle_retry_reply(
        RetryReplyCommand {
            user_id: user.user_id,
            conversation_id: ConversationId(id),
        },
        &ctx,
    )
    .await?;

    Ok((
        StatusCode::ACCEPTED,
        Json(RetriedReply {
            stream_url: format!("/api/chat/messages/{}/stream", retried.reply_id),
            reply_id: retried.reply_id.to_string(),
        }),
    ))
}

/// The repositories asked for, as `installations` says this user may see them.
/// One the user cannot see is `404` — the same as one that does not exist. A
/// repository asked for twice counts once.
async fn visible_repositories(
    ctx: &AppContext,
    user_id: UserId,
    requested: &[String],
) -> Result<Vec<ConversationRepository>, AppError> {
    let mut visible: HashMap<i64, _> =
        handle_list_user_repositories(ListUserRepositoriesQuery { user_id }, ctx)
            .await?
            .into_iter()
            .map(|r| (r.repository_id.0, r))
            .collect();

    let mut seen = HashSet::new();
    requested
        .iter()
        .filter(|raw| seen.insert(raw.as_str()))
        .map(|raw| {
            let repo = raw
                .parse::<i64>()
                .ok()
                .and_then(|id| visible.remove(&id))
                .ok_or(AppError::NotFound {
                    resource: "repository",
                })?;
            Ok(ConversationRepository {
                repository_id: repo.repository_id,
                installation_id: repo.installation_id,
                full_name: repo.full_name,
            })
        })
        .collect()
}

/// The frames the frontend's `ChatFrame` declares, one JSON object per SSE
/// message.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Frame {
    Sources { citations: Vec<CitationFrame> },
    Token { delta: String },
    Done { message_id: String },
    Error { code: &'static str, message: String },
}

#[derive(Debug, Serialize)]
struct CitationFrame {
    number: u32,
    repository: String,
    commit_sha: String,
    path: String,
    start_line: u32,
    end_line: u32,
}

impl From<CitationResponse> for CitationFrame {
    fn from(c: CitationResponse) -> Self {
        Self {
            number: c.number,
            repository: c.repository,
            commit_sha: c.commit_sha,
            path: c.path,
            start_line: c.start_line,
            end_line: c.end_line,
        }
    }
}

impl From<ReplyEvent> for Frame {
    fn from(event: ReplyEvent) -> Self {
        match event {
            ReplyEvent::Sources(citations) => Self::Sources {
                citations: citations.into_iter().map(CitationFrame::from).collect(),
            },
            ReplyEvent::Token(delta) => Self::Token { delta },
            ReplyEvent::Done { message_id } => Self::Done {
                message_id: message_id.to_string(),
            },
            ReplyEvent::Failed { message } => Self::Error {
                code: "reply_failed",
                message,
            },
        }
    }
}

/// Three modules in order: `chat` says what to search, `installations` says
/// which of those repositories the user may still read, `indexing` searches
/// them, and `chat` answers from what was found (ADR-011 decision 1).
///
/// A search that fails fails the answer rather than the request, so the
/// stream still opens and tells the user why.
async fn stream_reply(
    State(ctx): State<AppContext>,
    Path(id): Path<Uuid>,
    user: CurrentUser,
) -> Result<impl IntoResponse, AppError> {
    let reply_id = MessageId(id);
    let context = handle_get_reply_context(
        GetReplyContextQuery {
            user_id: user.user_id,
            reply_id,
        },
        &ctx,
    )
    .await?;

    let (sources, unindexed) = if context.needs_sources {
        match gather_sources(&ctx, user.user_id, &context).await {
            Ok(found) => found,
            Err(reason) => {
                handle_fail_reply(
                    FailReplyCommand {
                        user_id: user.user_id,
                        reply_id,
                        reason,
                    },
                    &ctx,
                )
                .await?;
                (Vec::new(), Vec::new())
            }
        }
    } else {
        (Vec::new(), Vec::new())
    };

    let reply = handle_stream_reply(
        StreamReplyCommand {
            user_id: user.user_id,
            reply_id,
            sources,
            unindexed,
        },
        &ctx,
    )
    .await?;

    let frames = UnboundedReceiverStream::new(reply.events).map(|event| {
        let frame = Frame::from(event);
        Ok::<_, Infallible>(
            Event::default()
                .json_data(&frame)
                .unwrap_or_else(|_| Event::default().data("{}")),
        )
    });
    // `no-transform` stops compressing proxies (Next's dev server among them)
    // from buffering the stream until it ends; `X-Accel-Buffering` does the
    // same for nginx.
    Ok((
        [
            (header::CACHE_CONTROL, "no-cache, no-transform"),
            (HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Sse::new(frames).keep_alive(KeepAlive::default()),
    ))
}

/// `Err` carries the reason shown to the user.
async fn gather_sources(
    ctx: &AppContext,
    user_id: UserId,
    context: &ReplyContextResponse,
) -> Result<(Vec<ReplySource>, Vec<RepoFullName>), String> {
    let visible: HashMap<i64, ()> =
        match handle_list_user_repositories(ListUserRepositoriesQuery { user_id }, ctx).await {
            Ok(repos) => repos.into_iter().map(|r| (r.repository_id.0, ())).collect(),
            Err(error) => {
                tracing::warn!(%error, "could not check repository access");
                return Err("Couldn't check your repository access. Try again.".to_owned());
            }
        };

    let names: HashMap<_, _> = context
        .repositories
        .iter()
        .filter(|r| visible.contains_key(&r.repository_id.0))
        .map(|r| (r.repository_id, r.full_name.clone()))
        .collect();
    if names.is_empty() {
        return Err(
            "You no longer have access to the repositories in this conversation.".to_owned(),
        );
    }

    let found = handle_search_code(
        SearchCodeQuery {
            repository_ids: names.keys().copied().collect(),
            text: context.search_text.clone(),
            limit: ctx.chat.max_sources,
        },
        ctx,
    )
    .await
    .map_err(|error| {
        tracing::warn!(%error, "code search failed");
        "Couldn't search the code right now. Try again in a moment.".to_owned()
    })?;

    let sources = found
        .matches
        .into_iter()
        .filter_map(|m| {
            Some(ReplySource {
                repository: names.get(&m.repository_id)?.clone(),
                commit_sha: m.commit_sha,
                path: m.path,
                language: m.language,
                start_line: m.start_line,
                end_line: m.end_line,
                text: m.text,
            })
        })
        .collect();
    let unindexed = found
        .unindexed
        .iter()
        .filter_map(|id| names.get(id).cloned())
        .collect();
    Ok((sources, unindexed))
}

#[derive(Debug, Deserialize)]
struct ListParams {
    limit: Option<i64>,
}

#[derive(Debug, Serialize)]
struct ConversationSummary {
    id: String,
    title: String,
    repositories: Vec<String>,
    updated_at: DateTime<Utc>,
}

async fn list_conversations(
    State(ctx): State<AppContext>,
    Query(params): Query<ListParams>,
    user: CurrentUser,
) -> Result<Json<Vec<ConversationSummary>>, AppError> {
    let conversations = handle_list_conversations(
        ListConversationsQuery {
            user_id: user.user_id,
            limit: params.limit.unwrap_or(30),
        },
        &ctx,
    )
    .await?;

    Ok(Json(
        conversations
            .into_iter()
            .map(|c| ConversationSummary {
                id: c.id.to_string(),
                title: c.title,
                repositories: c.repositories.into_iter().map(|r| r.0).collect(),
                updated_at: c.updated_at,
            })
            .collect(),
    ))
}

#[derive(Debug, Serialize)]
struct ConversationDetail {
    id: String,
    title: String,
    repositories: Vec<ConversationRepo>,
    messages: Vec<Message>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
struct ConversationRepo {
    repository_id: String,
    full_name: String,
}

#[derive(Debug, Serialize)]
struct Message {
    id: String,
    role: &'static str,
    content: String,
    status: &'static str,
    citations: Vec<CitationFrame>,
    error: Option<String>,
    created_at: DateTime<Utc>,
}

async fn get_conversation(
    State(ctx): State<AppContext>,
    Path(id): Path<Uuid>,
    user: CurrentUser,
) -> Result<Json<ConversationDetail>, AppError> {
    let conversation = handle_get_conversation(
        GetConversationQuery {
            user_id: user.user_id,
            conversation_id: ConversationId(id),
        },
        &ctx,
    )
    .await?;

    // Answers quote the code they were drawn from, so a conversation naming a
    // repository this user can no longer see is as gone as one that never
    // existed. The purge events normally delete it first; this covers an event
    // the in-memory bus lost (ADR-011 decision 4).
    let visible: HashSet<i64> = handle_list_user_repositories(
        ListUserRepositoriesQuery {
            user_id: user.user_id,
        },
        &ctx,
    )
    .await?
    .into_iter()
    .map(|r| r.repository_id.0)
    .collect();
    if !conversation
        .repositories
        .iter()
        .all(|r| visible.contains(&r.repository_id.0))
    {
        return Err(AppError::NotFound {
            resource: "conversation",
        });
    }

    Ok(Json(ConversationDetail {
        id: conversation.id.to_string(),
        title: conversation.title,
        repositories: conversation
            .repositories
            .into_iter()
            .map(|r| ConversationRepo {
                repository_id: r.repository_id.0.to_string(),
                full_name: r.full_name.0,
            })
            .collect(),
        messages: conversation
            .messages
            .into_iter()
            .map(|m| Message {
                id: m.id.to_string(),
                role: m.role,
                content: m.content,
                status: m.status,
                citations: m.citations.into_iter().map(CitationFrame::from).collect(),
                error: m.error,
                created_at: m.created_at,
            })
            .collect(),
        updated_at: conversation.updated_at,
    }))
}

async fn delete_conversation(
    State(ctx): State<AppContext>,
    Path(id): Path<Uuid>,
    user: CurrentUser,
) -> Result<StatusCode, AppError> {
    handle_delete_conversation(
        DeleteConversationCommand {
            user_id: user.user_id,
            conversation_id: ConversationId(id),
        },
        &ctx,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// chat/api.rs
//
// This is the ONLY public surface of this module.
// All Commands, Queries, and their handler functions live here.
// Handlers are thin — they delegate to application/ use cases.
//
// The module owns conversations: who asked what about which repositories, and
// what was answered. It does not retrieve code. The caller searches `indexing`
// and hands the matches to `StreamReplyCommand` (ADR-011 decision 1), so this
// module never depends on another one and could answer from any source.

use chrono::{DateTime, Utc};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::modules::chat::application::commands::{
    delete_conversation, fail_reply, retry_reply, send_message, stream_reply,
};
use crate::modules::chat::application::events::{
    on_installation_removed, on_installation_repo_removed, on_repo_access_revoked,
};
use crate::modules::chat::application::queries::{
    get_conversation, get_prompt_intent, get_reply_context, get_search_text, list_conversations,
};
use crate::modules::installations::{
    InstallationRemovedEvent, InstallationRepoRemovedEvent, RepoAccessRevokedEvent,
};
use crate::{
    infrastructure::AppContext,
    shared_kernel::{
        error::AppError,
        types::{ConversationId, InstallationId, MessageId, RepoFullName, RepositoryId, UserId},
    },
};

// ─── Events ──────────────────────────────────────────────────────────────────

pub use crate::modules::chat::domain::events::ConversationCreatedEvent;

// ─── Subscriptions ───────────────────────────────────────────────────────────

/// Conversations go when the code they quote can no longer be read by the
/// people who can open them (ADR-011 decision 4):
///
/// - **An installation is removed:** every conversation read through it.
/// - **A repository leaves an installation:** every conversation read through
///   that pair.
/// - **One user loses sight of a repository:** that user's conversations about it.
pub async fn subscribe(ctx: &AppContext) -> Vec<JoinHandle<()>> {
    let removed = ctx.clone();
    let repo_removed = ctx.clone();
    let revoked = ctx.clone();
    vec![
        ctx.events
            .subscribe(move |event: InstallationRemovedEvent| {
                on_installation_removed::run(event, removed.clone())
            })
            .await,
        ctx.events
            .subscribe(move |event: InstallationRepoRemovedEvent| {
                on_installation_repo_removed::run(event, repo_removed.clone())
            })
            .await,
        ctx.events
            .subscribe(move |event: RepoAccessRevokedEvent| {
                on_repo_access_revoked::run(event, revoked.clone())
            })
            .await,
    ]
}

// ─── Shared shapes ───────────────────────────────────────────────────────────

/// A repository a conversation is about, as the caller verified the user may
/// read it. Fixed when the conversation starts.
#[derive(Debug, Clone)]
pub struct ConversationRepository {
    pub repository_id: RepositoryId,
    pub installation_id: InstallationId,
    pub full_name: RepoFullName,
}

/// A source an answer may cite as `[number]`: enough to link to the exact
/// lines on GitHub.
#[derive(Debug, Clone)]
pub struct CitationResponse {
    pub number: u32,
    pub repository: String,
    pub commit_sha: String,
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
}

// ─── Commands ────────────────────────────────────────────────────────────────

// handle_send_message────────────────────────────────────────────────────────
/// Stores a question and an empty answer for it, starting a conversation when
/// `conversation_id` is `None`.
///
/// **No authorization of repositories happens here.** The caller has checked
/// the user may read every entry in `repositories`. Conversation ownership is
/// checked: someone else's conversation is `NotFound`.
///
/// Asking while the previous answer is still being written is a `Conflict`.
#[derive(Debug)]
pub struct SendMessageCommand {
    pub user_id: UserId,
    pub conversation_id: Option<ConversationId>,
    /// Used only when starting a conversation; an existing one keeps its own.
    pub repositories: Vec<ConversationRepository>,
    pub content: String,
}

#[derive(Debug)]
pub struct SendMessageResponse {
    pub conversation_id: ConversationId,
    pub message_id: MessageId,
    /// The answer to stream with `StreamReplyCommand`.
    pub reply_id: MessageId,
    pub created_conversation: bool,
}

#[tracing::instrument(skip(ctx, cmd), fields(user_id = cmd.user_id.0))]
pub async fn handle_send_message(
    cmd: SendMessageCommand,
    ctx: &AppContext,
) -> Result<SendMessageResponse, AppError> {
    send_message::run(cmd, ctx).await
}

// handle_stream_reply────────────────────────────────────────────────────────
/// Generates an answer from `sources`, streaming it as it is written.
///
/// Generation runs detached from the caller: a client that disconnects does
/// not lose the answer, which is stored when it completes. Streaming an
/// answer that already finished replays it. Streaming one another request is
/// generating is a `Conflict`.
#[derive(Debug)]
pub struct StreamReplyCommand {
    pub user_id: UserId,
    pub reply_id: MessageId,
    /// Best first. Numbered in this order for citation.
    pub sources: Vec<ReplySource>,
    /// Repositories that could not be searched because they have no index.
    pub unindexed: Vec<RepoFullName>,
}

/// One retrieved chunk of code.
#[derive(Debug, Clone)]
pub struct ReplySource {
    pub repository: RepoFullName,
    pub commit_sha: String,
    pub path: String,
    pub language: String,
    pub start_line: u32,
    pub end_line: u32,
    pub text: String,
}

/// What a stream carries, in order: the sources once, text as it is written,
/// then exactly one of `Done` or `Failed`.
#[derive(Debug, Clone)]
pub enum ReplyEvent {
    Sources(Vec<CitationResponse>),
    Token(String),
    Done { message_id: MessageId },
    Failed { message: String },
}

#[derive(Debug)]
pub struct ReplyStreamResponse {
    pub events: mpsc::UnboundedReceiver<ReplyEvent>,
}

#[tracing::instrument(skip(ctx, cmd), fields(reply_id = %cmd.reply_id, sources = cmd.sources.len()))]
pub async fn handle_stream_reply(
    cmd: StreamReplyCommand,
    ctx: &AppContext,
) -> Result<ReplyStreamResponse, AppError> {
    stream_reply::run(cmd, ctx.db.clone(), ctx.chat.clone()).await
}

// handle_fail_reply──────────────────────────────────────────────────────────
/// Marks a pending answer failed without generating it — for when the caller
/// could not gather sources. `reason` is shown to the user.
#[derive(Debug)]
pub struct FailReplyCommand {
    pub user_id: UserId,
    pub reply_id: MessageId,
    pub reason: String,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_fail_reply(cmd: FailReplyCommand, ctx: &AppContext) -> Result<(), AppError> {
    fail_reply::run(cmd, &ctx.db).await
}

// handle_retry_reply─────────────────────────────────────────────────────────
/// Sets the conversation's last answer up to be written again: its text,
/// sources and reason are cleared, and streaming it searches and generates
/// afresh from the question before it.
///
/// Only the last answer, and only once it has failed or been abandoned
/// unfinished; anything else is a `Conflict`. Someone else's conversation is
/// `NotFound`.
#[derive(Debug)]
pub struct RetryReplyCommand {
    pub user_id: UserId,
    pub conversation_id: ConversationId,
}

#[derive(Debug)]
pub struct RetryReplyResponse {
    /// The answer to stream with `StreamReplyCommand`; the same id as before.
    pub reply_id: MessageId,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_retry_reply(
    cmd: RetryReplyCommand,
    ctx: &AppContext,
) -> Result<RetryReplyResponse, AppError> {
    retry_reply::run(cmd, &ctx.db).await
}

// handle_delete_conversation─────────────────────────────────────────────────
/// Deletes a conversation and every message in it. Deleting one that does not
/// exist, or is not this user's, is `NotFound`.
#[derive(Debug)]
pub struct DeleteConversationCommand {
    pub user_id: UserId,
    pub conversation_id: ConversationId,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_delete_conversation(
    cmd: DeleteConversationCommand,
    ctx: &AppContext,
) -> Result<(), AppError> {
    delete_conversation::run(cmd, &ctx.db).await
}

// ─── Queries ─────────────────────────────────────────────────────────────────

// handle_get_reply_context───────────────────────────────────────────────────
/// What the caller needs to gather sources for an answer: the text to search
/// by and the repositories to search.
#[derive(Debug)]
pub struct GetReplyContextQuery {
    pub user_id: UserId,
    pub reply_id: MessageId,
}

#[derive(Debug)]
pub struct ReplyContextResponse {
    pub conversation_id: ConversationId,
    /// `false` when the answer is already written or being written, and the
    /// caller can stream it without searching.
    pub needs_sources: bool,
    /// The question, with the previous one when this is a follow-up.
    pub search_text: String,
    pub repositories: Vec<ConversationRepository>,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_get_reply_context(
    query: GetReplyContextQuery,
    ctx: &AppContext,
) -> Result<ReplyContextResponse, AppError> {
    get_reply_context::run(query, &ctx.db).await
}

// handle_get_search_text─────────────────────────────────────────────────────
/// The text a question is searched by, given the questions asked before it in
/// the same conversation, oldest first. It is what `handle_get_reply_context`
/// searches by, asked for without a stored conversation, so a retrieval
/// evaluation measures the rule chat uses rather than a copy of it.
#[derive(Debug)]
pub struct GetSearchTextQuery {
    pub question: String,
    pub earlier_questions: Vec<String>,
}

#[derive(Debug)]
pub struct SearchTextResponse {
    pub text: String,
}

#[tracing::instrument(skip(_ctx))]
pub async fn handle_get_search_text(
    query: GetSearchTextQuery,
    _ctx: &AppContext,
) -> Result<SearchTextResponse, AppError> {
    Ok(get_search_text::run(query))
}

// handle_list_conversations──────────────────────────────────────────────────
/// This user's conversations, most recently active first.
#[derive(Debug)]
pub struct ListConversationsQuery {
    pub user_id: UserId,
    pub limit: i64,
}

#[derive(Debug)]
pub struct ConversationSummaryResponse {
    pub id: ConversationId,
    pub title: String,
    pub repositories: Vec<RepoFullName>,
    pub updated_at: DateTime<Utc>,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_list_conversations(
    query: ListConversationsQuery,
    ctx: &AppContext,
) -> Result<Vec<ConversationSummaryResponse>, AppError> {
    list_conversations::run(query, &ctx.db).await
}

// handle_get_conversation────────────────────────────────────────────────────
/// One conversation with every message in order.
#[derive(Debug)]
pub struct GetConversationQuery {
    pub user_id: UserId,
    pub conversation_id: ConversationId,
}

#[derive(Debug)]
pub struct MessageResponse {
    pub id: MessageId,
    /// `user` or `assistant`.
    pub role: &'static str,
    pub content: String,
    /// `pending`, `streaming`, `complete` or `failed`.
    pub status: &'static str,
    pub citations: Vec<CitationResponse>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug)]
pub struct ConversationResponse {
    pub id: ConversationId,
    pub title: String,
    pub repositories: Vec<ConversationRepository>,
    pub messages: Vec<MessageResponse>,
    pub updated_at: DateTime<Utc>,
}

#[tracing::instrument(skip(ctx))]
pub async fn handle_get_conversation(
    query: GetConversationQuery,
    ctx: &AppContext,
) -> Result<ConversationResponse, AppError> {
    get_conversation::run(query, &ctx.db).await
}

// handle_get_prompt_intent───────────────────────────────────────────────────
/// What a prompt in the app's single input box is asking for (ADR-012): a
/// question about code, or one of the app's actions. Gemini picks one tool;
/// repository names it gives are matched against `repositories` and dropped if
/// they match nothing, so only repositories the caller listed can come back.
///
/// The user's recent conversations are offered by title, so a prompt can
/// reopen or delete one by what it was about.
///
/// Nothing is done here. The client acts on the intent, which keeps costly
/// actions behind its confirmation step.
#[derive(Debug)]
pub struct GetPromptIntentQuery {
    pub user_id: UserId,
    pub prompt: String,
    /// The user's repositories, as the caller verified them.
    pub repositories: Vec<IntentRepository>,
    pub focused_repository_id: Option<RepositoryId>,
    /// The conversation on screen, which "this chat" refers to.
    pub open_conversation_id: Option<ConversationId>,
}

#[derive(Debug, Clone)]
pub struct IntentRepository {
    pub repository_id: RepositoryId,
    pub full_name: RepoFullName,
    /// One of the index status strings, e.g. `indexed` or `stale`.
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptIntentResponse {
    /// `filter` is `all`, `indexed`, `never_indexed`, `stale`, `failed`,
    /// `indexing` or `attention`.
    List {
        filter: &'static str,
    },
    Status {
        repository_ids: Vec<RepositoryId>,
    },
    /// `branch` is a branch the user named, `default` for the default
    /// branch; `None` re-indexes the branch each index already follows.
    Index {
        repository_ids: Vec<RepositoryId>,
        branch: Option<String>,
    },
    /// Turn automatic re-indexing on or off for these repositories.
    SetAutoReindex {
        repository_ids: Vec<RepositoryId>,
        enabled: bool,
    },
    /// Install the App; `repository` is a link or `owner/name` the user named,
    /// unchecked, for the caller to resolve with `installations`.
    Install {
        repository: Option<String>,
    },
    Refresh,
    Ask {
        repository_ids: Vec<RepositoryId>,
        question: String,
    },
    NewChat,
    History,
    OpenConversation {
        conversation_id: ConversationId,
    },
    /// `None` when the prompt named no conversation and none is open. Only
    /// conversations of this user's can be named.
    DeleteConversation {
        conversation_id: Option<ConversationId>,
    },
    Reply {
        text: String,
    },
    /// Write this conversation's failed last answer again.
    RetryAnswer {
        conversation_id: ConversationId,
    },
    /// End this session, or `everywhere`, every session of this user's.
    SignOut {
        everywhere: bool,
    },
}

#[tracing::instrument(skip(ctx, query), fields(user_id = query.user_id.0, repositories = query.repositories.len()))]
pub async fn handle_get_prompt_intent(
    query: GetPromptIntentQuery,
    ctx: &AppContext,
) -> Result<PromptIntentResponse, AppError> {
    get_prompt_intent::run(query, &ctx.db, &ctx.chat).await
}

use std::sync::Arc;

use sqlx::PgPool;
use tokio::sync::mpsc::{self, UnboundedSender};

use crate::infrastructure::context::ChatContext;
use crate::modules::chat::api::{ReplyEvent, ReplyStreamResponse, StreamReplyCommand};
use crate::modules::chat::application::queries::citation_response;
use crate::modules::chat::domain::conversation::{Citation, MessageStatus, Role};
use crate::modules::chat::domain::ending;
use crate::modules::chat::domain::prompt::{
    SYSTEM_INSTRUCTION, Source, Turn, history_window, nothing_indexed, question_turn,
};
use crate::modules::chat::infrastructure::conversation_repository::{self, MessageRecord};
use crate::modules::chat::infrastructure::gemini_client::Generator;
use crate::shared_kernel::{error::AppError, types::MessageId};

pub(crate) async fn run(
    cmd: StreamReplyCommand,
    db: PgPool,
    chat: Arc<ChatContext>,
) -> Result<ReplyStreamResponse, AppError> {
    let (tx, events) = mpsc::unbounded_channel();
    let not_found = || AppError::NotFound { resource: "reply" };

    let reply = conversation_repository::find_reply(cmd.user_id, cmd.reply_id, &db)
        .await?
        .ok_or_else(not_found)?;

    if !conversation_repository::claim_reply(cmd.reply_id, &db).await? {
        let reply = if reply.status.is_settled() {
            reply
        } else {
            conversation_repository::find_reply(cmd.user_id, cmd.reply_id, &db)
                .await?
                .ok_or_else(not_found)?
        };
        if !reply.status.is_settled() {
            return Err(AppError::Conflict(
                "this answer is already being written".to_owned(),
            ));
        }
        replay(
            cmd.reply_id,
            reply.status,
            reply.content,
            reply.citations,
            reply.error,
            &tx,
        );
        return Ok(ReplyStreamResponse { events });
    }

    let earlier =
        conversation_repository::messages(reply.conversation_id, Some(cmd.reply_id), &db).await?;
    let (question, history) = split_question(earlier);

    let sources: Vec<Source> = cmd
        .sources
        .into_iter()
        .zip(1..)
        .map(|(s, number)| Source {
            citation: Citation {
                number,
                repository: s.repository.0,
                commit_sha: s.commit_sha,
                path: s.path,
                start_line: s.start_line,
                end_line: s.end_line,
            },
            language: s.language,
            text: s.text,
        })
        .collect();
    let citations: Vec<Citation> = sources.iter().map(|s| s.citation.clone()).collect();
    let unindexed: Vec<String> = cmd.unindexed.into_iter().map(|r| r.0).collect();

    let canned = (sources.is_empty() && !unindexed.is_empty()).then(|| nothing_indexed(&unindexed));
    let mut turns = history_window(history, chat.history_messages);
    turns.push(Turn {
        role: Role::User,
        text: question_turn(&question, &sources, &unindexed),
    });

    let _ = tx.send(ReplyEvent::Sources(
        citations.iter().cloned().map(citation_response).collect(),
    ));
    tokio::spawn(generate(
        db,
        chat,
        cmd.reply_id,
        turns,
        citations,
        canned,
        tx,
    ));

    Ok(ReplyStreamResponse { events })
}

/// The last question, and the exchanges before it that were answered. A
/// question whose answer failed is left out with its answer, so the model sees
/// question, answer, question — never two questions in a row.
fn split_question(earlier: Vec<MessageRecord>) -> (String, Vec<Turn>) {
    let mut messages = earlier.into_iter().peekable();
    let mut history = Vec::new();
    let mut question = String::new();

    while let Some(message) = messages.next() {
        if message.role != Role::User {
            continue;
        }
        match messages.peek() {
            Some(answer) if answer.role == Role::Assistant => {
                if answer.status == MessageStatus::Complete {
                    history.push(Turn {
                        role: Role::User,
                        text: message.content,
                    });
                    history.push(Turn {
                        role: Role::Assistant,
                        text: answer.content.clone(),
                    });
                }
            }
            _ => question = message.content,
        }
    }
    (question, history)
}

/// Runs detached from the request, so the answer is written and stored even if
/// the client leaves. Send errors are ignored for the same reason: nobody
/// listening is not a failure.
async fn generate(
    db: PgPool,
    chat: Arc<ChatContext>,
    reply_id: MessageId,
    turns: Vec<Turn>,
    citations: Vec<Citation>,
    canned: Option<String>,
    tx: UnboundedSender<ReplyEvent>,
) {
    let mut partial = String::new();
    let mut cut_off = None;
    let result = match canned {
        Some(text) => {
            let _ = tx.send(ReplyEvent::Token(text.clone()));
            Ok(text)
        }
        None => {
            let generator = Generator {
                http: &chat.http,
                api_key: &chat.gemini_api_key,
                model: &chat.model,
                thinking_level: chat.thinking_level.as_deref(),
            };
            generator
                .stream(SYSTEM_INSTRUCTION, &turns, |text| {
                    partial.push_str(text);
                    let _ = tx.send(ReplyEvent::Token(text.to_owned()));
                })
                .await
                .map(|generated| {
                    cut_off = ending::cut_off(generated.finish_reason.as_deref());
                    generated.text
                })
        }
    };

    let stored = match (result, cut_off) {
        (Ok(answer), None) => {
            conversation_repository::complete_reply(reply_id, &answer, &citations, &db)
                .await
                .map(|()| ReplyEvent::Done {
                    message_id: reply_id,
                })
        }
        (Ok(answer), Some(reason)) => {
            tracing::warn!(%reply_id, reason, "answer ended early");
            let message = format!("{reason}.");
            conversation_repository::fail_reply(reply_id, &message, &answer, &citations, &db)
                .await
                .map(|()| ReplyEvent::Failed { message })
        }
        (Err(error), _) => {
            tracing::warn!(%error, %reply_id, "answer generation failed");
            let message = user_message(&error);
            conversation_repository::fail_reply(reply_id, &message, &partial, &citations, &db)
                .await
                .map(|()| ReplyEvent::Failed { message })
        }
    };

    let last = stored.unwrap_or_else(|error| {
        tracing::error!(%error, %reply_id, "could not store the answer");
        ReplyEvent::Failed {
            message: "The answer couldn't be saved.".to_owned(),
        }
    });
    let _ = tx.send(last);
}

fn replay(
    reply_id: MessageId,
    status: MessageStatus,
    content: String,
    citations: Vec<Citation>,
    error: Option<String>,
    tx: &UnboundedSender<ReplyEvent>,
) {
    let _ = tx.send(ReplyEvent::Sources(
        citations.into_iter().map(citation_response).collect(),
    ));
    if !content.is_empty() {
        let _ = tx.send(ReplyEvent::Token(content));
    }
    let _ = tx.send(match status {
        MessageStatus::Complete => ReplyEvent::Done {
            message_id: reply_id,
        },
        _ => ReplyEvent::Failed {
            message: error.unwrap_or_else(|| "This answer failed.".to_owned()),
        },
    });
}

fn user_message(error: &AppError) -> String {
    match error {
        AppError::Validation(reason) => {
            let mut chars = reason.chars();
            chars.next().map_or_else(String::new, |first| {
                format!("{}{}.", first.to_uppercase(), chars.as_str())
            })
        }
        AppError::Unavailable { .. } => {
            "The model didn't respond. Try asking again in a moment.".to_owned()
        }
        _ => "Something went wrong while answering.".to_owned(),
    }
}

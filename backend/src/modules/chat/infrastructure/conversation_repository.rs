use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::modules::chat::api::ConversationRepository;
use crate::modules::chat::domain::conversation::{Citation, MessageStatus, Role, STALE_REPLY_SECS};
use crate::shared_kernel::{
    error::AppError,
    types::{ConversationId, InstallationId, MessageId, RepoFullName, RepositoryId, UserId},
};

pub(in crate::modules::chat) struct NewExchange {
    pub(in crate::modules::chat) conversation_id: ConversationId,
    pub(in crate::modules::chat) message_id: MessageId,
    pub(in crate::modules::chat) reply_id: MessageId,
}

pub(in crate::modules::chat) struct ReplyRecord {
    pub(in crate::modules::chat) conversation_id: ConversationId,
    pub(in crate::modules::chat) status: MessageStatus,
    pub(in crate::modules::chat) content: String,
    pub(in crate::modules::chat) citations: Vec<Citation>,
    pub(in crate::modules::chat) error: Option<String>,
}

pub(in crate::modules::chat) struct MessageRecord {
    pub(in crate::modules::chat) id: MessageId,
    pub(in crate::modules::chat) role: Role,
    pub(in crate::modules::chat) content: String,
    pub(in crate::modules::chat) status: MessageStatus,
    pub(in crate::modules::chat) citations: Vec<Citation>,
    pub(in crate::modules::chat) error: Option<String>,
    pub(in crate::modules::chat) created_at: DateTime<Utc>,
}

pub(in crate::modules::chat) struct ConversationRecord {
    pub(in crate::modules::chat) id: ConversationId,
    pub(in crate::modules::chat) title: String,
    pub(in crate::modules::chat) repositories: Vec<RepoFullName>,
    pub(in crate::modules::chat) updated_at: DateTime<Utc>,
}

fn status(raw: &str) -> Result<MessageStatus, AppError> {
    MessageStatus::parse(raw)
        .ok_or_else(|| AppError::internal(anyhow::anyhow!("unknown message status {raw:?}")))
}

fn citations(raw: &str) -> Result<Vec<Citation>, AppError> {
    serde_json::from_str(raw).map_err(AppError::internal)
}

async fn insert_exchange(
    tx: &mut Transaction<'_, Postgres>,
    conversation_id: ConversationId,
    question: &str,
) -> Result<NewExchange, AppError> {
    let message_id = Uuid::new_v4();
    let reply_id = Uuid::new_v4();
    // Two statements, so the question always takes the lower `seq`.
    sqlx::query!(
        r#"
        INSERT INTO messages (id, conversation_id, role, content, status)
        VALUES ($1, $2, 'user', $3, 'complete')
        "#,
        message_id,
        conversation_id.0,
        question
    )
    .execute(&mut **tx)
    .await
    .map_err(AppError::internal)?;
    sqlx::query!(
        r#"
        INSERT INTO messages (id, conversation_id, role, content, status)
        VALUES ($1, $2, 'assistant', '', 'pending')
        "#,
        reply_id,
        conversation_id.0
    )
    .execute(&mut **tx)
    .await
    .map_err(AppError::internal)?;

    Ok(NewExchange {
        conversation_id,
        message_id: MessageId(message_id),
        reply_id: MessageId(reply_id),
    })
}

/// A new conversation, its repositories, and its first question, in one
/// transaction.
pub(in crate::modules::chat) async fn create_conversation(
    user_id: UserId,
    title: &str,
    repositories: &[ConversationRepository],
    question: &str,
    db: &PgPool,
) -> Result<NewExchange, AppError> {
    let mut tx = db.begin().await.map_err(AppError::internal)?;
    let id = Uuid::new_v4();

    sqlx::query!(
        "INSERT INTO conversations (id, user_id, title) VALUES ($1, $2, $3)",
        id,
        user_id.0,
        title
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;

    let repository_ids: Vec<i64> = repositories.iter().map(|r| r.repository_id.0).collect();
    let installation_ids: Vec<i64> = repositories.iter().map(|r| r.installation_id.0).collect();
    let full_names: Vec<String> = repositories.iter().map(|r| r.full_name.0.clone()).collect();
    sqlx::query!(
        r#"
        INSERT INTO conversation_repositories
            (conversation_id, repository_id, installation_id, full_name)
        SELECT $1, * FROM UNNEST($2::bigint[], $3::bigint[], $4::text[])
        ON CONFLICT DO NOTHING
        "#,
        id,
        &repository_ids,
        &installation_ids,
        &full_names
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;

    let exchange = insert_exchange(&mut tx, ConversationId(id), question).await?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(exchange)
}

/// Adds a question to an existing conversation of this user's. An answer left
/// unfinished for longer than `STALE_REPLY_SECS` is failed first, so a closed
/// tab does not block the conversation for good.
pub(in crate::modules::chat) async fn append_question(
    user_id: UserId,
    conversation_id: ConversationId,
    question: &str,
    db: &PgPool,
) -> Result<NewExchange, AppError> {
    let mut tx = db.begin().await.map_err(AppError::internal)?;

    let owned = sqlx::query_scalar!(
        r#"
        UPDATE conversations SET updated_at = now()
        WHERE id = $1 AND user_id = $2
        RETURNING id
        "#,
        conversation_id.0,
        user_id.0
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    if owned.is_none() {
        return Err(AppError::NotFound {
            resource: "conversation",
        });
    }

    sqlx::query!(
        r#"
        UPDATE messages
        SET status = 'failed', error = 'This answer was interrupted.', updated_at = now()
        WHERE conversation_id = $1
          AND status IN ('pending', 'streaming')
          AND updated_at < now() - make_interval(secs => $2)
        "#,
        conversation_id.0,
        STALE_REPLY_SECS
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;

    let busy = sqlx::query_scalar!(
        r#"
        SELECT EXISTS (
            SELECT 1 FROM messages
            WHERE conversation_id = $1 AND status IN ('pending', 'streaming')
        ) AS "busy!"
        "#,
        conversation_id.0
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    if busy {
        return Err(AppError::Conflict(
            "the previous answer is still being written".to_owned(),
        ));
    }

    let exchange = insert_exchange(&mut tx, conversation_id, question).await?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(exchange)
}

/// The answer, if it is one and belongs to a conversation of this user's.
pub(in crate::modules::chat) async fn find_reply(
    user_id: UserId,
    reply_id: MessageId,
    db: &PgPool,
) -> Result<Option<ReplyRecord>, AppError> {
    let row = sqlx::query!(
        r#"
        SELECT m.conversation_id, m.status, m.content, m.citations::text AS "citations!", m.error
        FROM messages m
        JOIN conversations c ON c.id = m.conversation_id
        WHERE m.id = $1 AND m.role = 'assistant' AND c.user_id = $2
        "#,
        reply_id.0,
        user_id.0
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::internal)?;

    row.map(|r| {
        Ok(ReplyRecord {
            conversation_id: ConversationId(r.conversation_id),
            status: status(&r.status)?,
            content: r.content,
            citations: citations(&r.citations)?,
            error: r.error,
        })
    })
    .transpose()
}

pub(in crate::modules::chat) async fn repositories(
    conversation_id: ConversationId,
    db: &PgPool,
) -> Result<Vec<ConversationRepository>, AppError> {
    let rows = sqlx::query!(
        r#"
        SELECT repository_id, installation_id, full_name
        FROM conversation_repositories
        WHERE conversation_id = $1
        ORDER BY full_name
        "#,
        conversation_id.0
    )
    .fetch_all(db)
    .await
    .map_err(AppError::internal)?;

    Ok(rows
        .into_iter()
        .map(|r| ConversationRepository {
            repository_id: RepositoryId(r.repository_id),
            installation_id: InstallationId(r.installation_id),
            full_name: RepoFullName(r.full_name),
        })
        .collect())
}

/// Every message in the conversation, oldest first. With `before`, only the
/// ones written before that message. Ordered by `seq`: a question and its
/// answer can share a timestamp.
pub(in crate::modules::chat) async fn messages(
    conversation_id: ConversationId,
    before: Option<MessageId>,
    db: &PgPool,
) -> Result<Vec<MessageRecord>, AppError> {
    let rows = sqlx::query!(
        r#"
        SELECT id, role, content, status, citations::text AS "citations!", error, created_at
        FROM messages
        WHERE conversation_id = $1
          AND ($2::uuid IS NULL OR seq < (SELECT seq FROM messages WHERE id = $2))
        ORDER BY seq
        "#,
        conversation_id.0,
        before.map(|m| m.0)
    )
    .fetch_all(db)
    .await
    .map_err(AppError::internal)?;

    rows.into_iter()
        .map(|r| {
            Ok(MessageRecord {
                id: MessageId(r.id),
                role: Role::parse(&r.role)
                    .ok_or_else(|| AppError::internal(anyhow::anyhow!("unknown role")))?,
                content: r.content,
                status: status(&r.status)?,
                citations: citations(&r.citations)?,
                error: r.error,
                created_at: r.created_at,
            })
        })
        .collect()
}

/// Takes the answer for one request to generate. `false` when it is settled
/// or another request is generating it. An answer whose generator went quiet
/// past `STALE_REPLY_SECS` can be taken over.
pub(in crate::modules::chat) async fn claim_reply(
    reply_id: MessageId,
    db: &PgPool,
) -> Result<bool, AppError> {
    let claimed = sqlx::query_scalar!(
        r#"
        UPDATE messages SET status = 'streaming', updated_at = now()
        WHERE id = $1
          AND (status = 'pending'
               OR (status = 'streaming'
                   AND updated_at < now() - make_interval(secs => $2)))
        RETURNING id
        "#,
        reply_id.0,
        STALE_REPLY_SECS
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::internal)?;
    Ok(claimed.is_some())
}

pub(in crate::modules::chat) async fn complete_reply(
    reply_id: MessageId,
    content: &str,
    cited: &[Citation],
    db: &PgPool,
) -> Result<(), AppError> {
    let cited = serde_json::to_string(cited).map_err(AppError::internal)?;
    sqlx::query!(
        r#"
        UPDATE messages
        SET status = 'complete', content = $2, citations = $3::text::jsonb, updated_at = now()
        WHERE id = $1
        "#,
        reply_id.0,
        content,
        cited
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// Fails an answer that is not finished, keeping what was written of it and
/// the sources it could cite, so its `[n]` markers still resolve. A settled
/// answer is left alone.
pub(in crate::modules::chat) async fn fail_reply(
    reply_id: MessageId,
    reason: &str,
    partial: &str,
    cited: &[Citation],
    db: &PgPool,
) -> Result<(), AppError> {
    let cited = serde_json::to_string(cited).map_err(AppError::internal)?;
    sqlx::query!(
        r#"
        UPDATE messages
        SET status = 'failed', error = $2, content = $3, citations = $4::text::jsonb,
            updated_at = now()
        WHERE id = $1 AND status IN ('pending', 'streaming')
        "#,
        reply_id.0,
        reason,
        partial,
        cited
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

/// Sets the conversation's last answer back to pending, so streaming it
/// generates it again from the question before it. Only an answer that failed,
/// or was abandoned unfinished past `STALE_REPLY_SECS`, is retried. `None`
/// when there is no such answer; whether the conversation is this user's is
/// the caller's to tell apart.
pub(in crate::modules::chat) async fn retry_last_reply(
    user_id: UserId,
    conversation_id: ConversationId,
    db: &PgPool,
) -> Result<Option<MessageId>, AppError> {
    let retried = sqlx::query_scalar!(
        r#"
        UPDATE messages m
        SET status = 'pending', content = '', error = NULL, citations = '[]'::jsonb,
            updated_at = now()
        FROM conversations c
        WHERE c.id = m.conversation_id AND c.id = $1 AND c.user_id = $2
          AND m.role = 'assistant'
          AND m.seq = (SELECT max(seq) FROM messages WHERE conversation_id = $1)
          AND (m.status = 'failed'
               OR (m.status IN ('pending', 'streaming')
                   AND m.updated_at < now() - make_interval(secs => $3)))
        RETURNING m.id
        "#,
        conversation_id.0,
        user_id.0,
        STALE_REPLY_SECS
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::internal)?;
    Ok(retried.map(MessageId))
}

pub(in crate::modules::chat) async fn list_conversations(
    user_id: UserId,
    limit: i64,
    db: &PgPool,
) -> Result<Vec<ConversationRecord>, AppError> {
    let rows = sqlx::query!(
        r#"
        SELECT c.id, c.title, c.updated_at,
               COALESCE(array_agg(r.full_name ORDER BY r.full_name)
                        FILTER (WHERE r.full_name IS NOT NULL), '{}') AS "repositories!"
        FROM conversations c
        LEFT JOIN conversation_repositories r ON r.conversation_id = c.id
        WHERE c.user_id = $1
        GROUP BY c.id
        ORDER BY c.updated_at DESC
        LIMIT $2
        "#,
        user_id.0,
        limit
    )
    .fetch_all(db)
    .await
    .map_err(AppError::internal)?;

    Ok(rows
        .into_iter()
        .map(|r| ConversationRecord {
            id: ConversationId(r.id),
            title: r.title,
            repositories: r.repositories.into_iter().map(RepoFullName).collect(),
            updated_at: r.updated_at,
        })
        .collect())
}

pub(in crate::modules::chat) async fn find_conversation(
    user_id: UserId,
    conversation_id: ConversationId,
    db: &PgPool,
) -> Result<Option<(String, DateTime<Utc>)>, AppError> {
    let row = sqlx::query!(
        "SELECT title, updated_at FROM conversations WHERE id = $1 AND user_id = $2",
        conversation_id.0,
        user_id.0
    )
    .fetch_optional(db)
    .await
    .map_err(AppError::internal)?;
    Ok(row.map(|r| (r.title, r.updated_at)))
}

pub(in crate::modules::chat) async fn delete_conversation(
    user_id: UserId,
    conversation_id: ConversationId,
    db: &PgPool,
) -> Result<bool, AppError> {
    let deleted = sqlx::query!(
        "DELETE FROM conversations WHERE id = $1 AND user_id = $2",
        conversation_id.0,
        user_id.0
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(deleted.rows_affected() > 0)
}

/// Every conversation that read through an installation, whoever asked it.
pub(in crate::modules::chat) async fn delete_for_installation(
    installation_id: InstallationId,
    db: &PgPool,
) -> Result<u64, AppError> {
    let deleted = sqlx::query!(
        r#"
        DELETE FROM conversations c
        WHERE EXISTS (
            SELECT 1 FROM conversation_repositories r
            WHERE r.conversation_id = c.id AND r.installation_id = $1
        )
        "#,
        installation_id.0
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(deleted.rows_affected())
}

/// Every conversation that read one repository through one installation.
pub(in crate::modules::chat) async fn delete_for_repository(
    installation_id: InstallationId,
    repository_id: RepositoryId,
    db: &PgPool,
) -> Result<u64, AppError> {
    let deleted = sqlx::query!(
        r#"
        DELETE FROM conversations c
        WHERE EXISTS (
            SELECT 1 FROM conversation_repositories r
            WHERE r.conversation_id = c.id
              AND r.installation_id = $1
              AND r.repository_id = $2
        )
        "#,
        installation_id.0,
        repository_id.0
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(deleted.rows_affected())
}

/// One user's conversations that include a repository.
pub(in crate::modules::chat) async fn delete_for_user_repository(
    user_id: UserId,
    repository_id: RepositoryId,
    db: &PgPool,
) -> Result<u64, AppError> {
    let deleted = sqlx::query!(
        r#"
        DELETE FROM conversations c
        WHERE c.user_id = $1
          AND EXISTS (
              SELECT 1 FROM conversation_repositories r
              WHERE r.conversation_id = c.id AND r.repository_id = $2
          )
        "#,
        user_id.0,
        repository_id.0
    )
    .execute(db)
    .await
    .map_err(AppError::internal)?;
    Ok(deleted.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::test_db;

    fn unique() -> i64 {
        i64::try_from(Uuid::new_v4().as_u128() as u64 >> 2).unwrap_or(i64::MAX)
    }

    async fn user(db: &PgPool) -> Result<UserId, AppError> {
        let github_id = unique();
        let id = sqlx::query_scalar(
            "INSERT INTO users (github_id, username) VALUES ($1, $2) RETURNING id",
        )
        .bind(github_id)
        .bind(format!("tester-{github_id}"))
        .fetch_one(db)
        .await
        .map_err(AppError::internal)?;
        Ok(UserId(id))
    }

    /// A conversation about one repository, read through one installation.
    async fn conversation(
        db: &PgPool,
        user: UserId,
        repository: RepositoryId,
        installation: InstallationId,
    ) -> Result<Uuid, AppError> {
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO conversations (id, user_id, title) VALUES ($1, $2, 'probe')")
            .bind(id)
            .bind(user.0)
            .execute(db)
            .await
            .map_err(AppError::internal)?;
        sqlx::query(
            "INSERT INTO conversation_repositories
                 (conversation_id, repository_id, installation_id, full_name)
             VALUES ($1, $2, $3, 'tester/app')",
        )
        .bind(id)
        .bind(repository.0)
        .bind(installation.0)
        .execute(db)
        .await
        .map_err(AppError::internal)?;
        Ok(id)
    }

    async fn exists(db: &PgPool, id: Uuid) -> Result<bool, AppError> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM conversations WHERE id = $1)")
            .bind(id)
            .fetch_one(db)
            .await
            .map_err(AppError::internal)
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn each_removal_deletes_only_the_conversations_it_names() -> Result<(), AppError> {
        let db = test_db::pool().await;
        let (alice, bob) = (user(&db).await?, user(&db).await?);
        let (installation, other_installation) =
            (InstallationId(unique()), InstallationId(unique()));
        let (repository, other_repository) = (RepositoryId(unique()), RepositoryId(unique()));
        let alices = conversation(&db, alice, repository, installation).await?;
        let bobs = conversation(&db, bob, repository, installation).await?;
        let elsewhere = conversation(&db, alice, other_repository, other_installation).await?;

        assert_eq!(delete_for_user_repository(alice, repository, &db).await?, 1);
        assert!(!exists(&db, alices).await? && exists(&db, bobs).await?);

        assert_eq!(
            delete_for_repository(installation, repository, &db).await?,
            1
        );
        assert!(!exists(&db, bobs).await? && exists(&db, elsewhere).await?);

        assert_eq!(delete_for_installation(other_installation, &db).await?, 1);
        assert!(!exists(&db, elsewhere).await?);
        Ok(())
    }

    async fn started(db: &PgPool, user: UserId) -> Result<NewExchange, AppError> {
        let repository = ConversationRepository {
            repository_id: RepositoryId(unique()),
            installation_id: InstallationId(unique()),
            full_name: RepoFullName("tester/app".to_owned()),
        };
        create_conversation(user, "probe", &[repository], "first?", db).await
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn a_conversation_reads_back_in_the_order_it_was_written() -> Result<(), AppError> {
        let db = test_db::pool().await;
        let alice = user(&db).await?;
        let first = started(&db, alice).await?;
        complete_reply(first.reply_id, "first answer", &[], &db).await?;
        let second = append_question(alice, first.conversation_id, "second?", &db).await?;

        let ids =
            |records: Vec<MessageRecord>| records.into_iter().map(|m| m.id.0).collect::<Vec<_>>();
        assert_eq!(
            ids(messages(first.conversation_id, None, &db).await?),
            [
                first.message_id.0,
                first.reply_id.0,
                second.message_id.0,
                second.reply_id.0
            ]
        );
        assert_eq!(
            ids(messages(first.conversation_id, Some(second.reply_id), &db).await?),
            [first.message_id.0, first.reply_id.0, second.message_id.0]
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn a_failed_answer_keeps_its_text_reason_and_sources() -> Result<(), AppError> {
        let db = test_db::pool().await;
        let alice = user(&db).await?;
        let exchange = started(&db, alice).await?;
        let source = Citation {
            number: 1,
            repository: "tester/app".to_owned(),
            commit_sha: "abc".to_owned(),
            path: "src/lib.rs".to_owned(),
            start_line: 1,
            end_line: 9,
        };
        fail_reply(
            exchange.reply_id,
            "Cut off.",
            "partial [1]",
            std::slice::from_ref(&source),
            &db,
        )
        .await?;
        fail_reply(exchange.reply_id, "again", "", &[], &db).await?;

        let reply = find_reply(alice, exchange.reply_id, &db)
            .await?
            .ok_or(AppError::NotFound { resource: "reply" })?;
        assert_eq!(reply.status, MessageStatus::Failed);
        assert_eq!(reply.content, "partial [1]");
        assert_eq!(reply.error.as_deref(), Some("Cut off."));
        assert_eq!(reply.citations, [source]);
        Ok(())
    }

    #[tokio::test]
    #[ignore = "needs Postgres from docker-compose.dev.yml"]
    async fn only_a_failed_last_answer_is_retried_and_it_starts_clean() -> Result<(), AppError> {
        let db = test_db::pool().await;
        let (alice, bob) = (user(&db).await?, user(&db).await?);
        let first = started(&db, alice).await?;
        let retry = |who| retry_last_reply(who, first.conversation_id, &db);

        assert_eq!(retry(alice).await?, None, "still pending, not abandoned");
        fail_reply(first.reply_id, "Cut off.", "partial", &[], &db).await?;
        assert_eq!(retry(bob).await?, None, "someone else's conversation");
        assert_eq!(retry(alice).await?, Some(first.reply_id));

        let reply = find_reply(alice, first.reply_id, &db)
            .await?
            .ok_or(AppError::NotFound { resource: "reply" })?;
        assert_eq!(reply.status, MessageStatus::Pending);
        assert_eq!((reply.content.as_str(), reply.error), ("", None));

        complete_reply(first.reply_id, "answer", &[], &db).await?;
        let second = append_question(alice, first.conversation_id, "second?", &db).await?;
        fail_reply(second.reply_id, "Cut off.", "", &[], &db).await?;
        assert_eq!(
            retry(alice).await?,
            Some(second.reply_id),
            "the last answer only"
        );
        Ok(())
    }
}

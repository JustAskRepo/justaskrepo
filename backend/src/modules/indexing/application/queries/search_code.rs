use std::collections::HashSet;

use crate::infrastructure::context::IndexingContext;
use crate::modules::indexing::api::{CodeMatchResponse, SearchCodeQuery, SearchCodeResponse};
use crate::modules::indexing::infrastructure::gemini_embedder::{Embedder, TaskType};
use crate::modules::indexing::infrastructure::{job_repository, vector_store};
use crate::shared_kernel::error::AppError;

/// More than this is a context window spent on marginal matches.
const MAX_LIMIT: usize = 50;

/// Embeds the question as a query and searches the live generation of every
/// repository asked about. Repositories with no live index are reported back
/// rather than failing the search, so a question across three repositories
/// still gets an answer while one of them indexes.
#[tracing::instrument(skip_all, fields(repositories = query.repository_ids.len()), err)]
pub(crate) async fn run(
    query: SearchCodeQuery,
    db: &sqlx::PgPool,
    indexing: &IndexingContext,
) -> Result<SearchCodeResponse, AppError> {
    let text = query.text.trim();
    if text.is_empty() {
        return Err(AppError::Validation("search text is empty".to_owned()));
    }

    let ids: Vec<i64> = query.repository_ids.iter().map(|r| r.0).collect();
    let generations = job_repository::current_generations(&ids, db).await?;
    let live: HashSet<_> = generations.iter().map(|(repo, _)| *repo).collect();
    let unindexed = query
        .repository_ids
        .iter()
        .copied()
        .filter(|repo| !live.contains(repo))
        .collect();

    if generations.is_empty() {
        return Ok(SearchCodeResponse {
            matches: Vec::new(),
            unindexed,
        });
    }

    let embedder = Embedder {
        http: &indexing.http,
        api_key: &indexing.gemini_api_key,
        model: &indexing.embedding_model,
        dimensions: indexing.embedding_dimensions,
    };
    let vector = embedder
        .embed(&[text.to_owned()], TaskType::Query)
        .await?
        .pop()
        .ok_or_else(|| AppError::internal(anyhow::anyhow!("embedder returned no vector")))?;

    let limit = query.limit.clamp(1, MAX_LIMIT) as u64;
    let matches = vector_store::search(
        &indexing.qdrant,
        &indexing.collection,
        vector,
        &generations,
        limit,
    )
    .await?
    .into_iter()
    .map(|m| CodeMatchResponse {
        repository_id: m.repository_id,
        commit_sha: m.commit_sha,
        path: m.path,
        language: m.language,
        start_line: m.start_line,
        end_line: m.end_line,
        text: m.text,
        score: m.score,
    })
    .collect();

    Ok(SearchCodeResponse { matches, unindexed })
}

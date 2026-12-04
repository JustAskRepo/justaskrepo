// One job, start to finish: cloning -> chunking -> embedding -> storing.
//
// Errors are translated into a `FailureReason` here, at the stage they happen,
// because only here is it known what the user should be told. The upstream
// error is logged alongside.

use crate::{
    infrastructure::AppContext,
    modules::installations::{GetInstallationTokenQuery, handle_get_installation_token},
    shared_kernel::error::AppError,
};

use crate::modules::indexing::domain::chunk::Chunk;
use crate::modules::indexing::domain::job::{FailureReason, JobStage};
use crate::modules::indexing::infrastructure::gemini_embedder::{Embedder, MAX_BATCH, TaskType};
use crate::modules::indexing::infrastructure::job_repository::{self, JobRecord};
use crate::modules::indexing::infrastructure::vector_store::{self, Generation};
use crate::modules::indexing::infrastructure::{code_chunker, github_source, progress_store};

pub(super) enum Outcome {
    Completed {
        commit_sha: String,
        chunks: usize,
    },
    /// The job stopped being ours mid-run — an uninstall cancelled it.
    Cancelled,
}

/// Progress at the end of each stage before embedding, which is the long one
/// and fills the rest of the bar batch by batch.
const FETCHED_PCT: u8 = 5;
const CHUNKED_PCT: u8 = 10;
const EMBEDDED_PCT: u8 = 95;

fn because(reason: FailureReason) -> impl FnOnce(AppError) -> FailureReason {
    move |error| {
        tracing::warn!(%error, %reason, "index job stage failed");
        reason
    }
}

pub(super) async fn run(job: &JobRecord, ctx: &AppContext) -> Result<Outcome, FailureReason> {
    let indexing = &ctx.indexing;
    let db = &ctx.db;

    // ── cloning ─────────────────────────────────────────────────────────────
    let token = handle_get_installation_token(
        GetInstallationTokenQuery {
            installation_id: job.installation_id,
        },
        ctx,
    )
    .await
    .map_err(because(FailureReason::SourceUnavailable))?
    .token;

    let commit_sha =
        github_source::resolve_commit(&job.full_name, &job.git_ref, &token, &indexing.http)
            .await
            .map_err(because(FailureReason::SourceUnavailable))?;
    job_repository::set_commit(job.id, &commit_sha, db)
        .await
        .map_err(because(FailureReason::Internal))?;

    let files = github_source::fetch_files(
        &job.full_name,
        &commit_sha,
        &token,
        indexing.max_file_bytes,
        &indexing.http,
    )
    .await
    .map_err(|error| match error {
        AppError::Validation(_) => because(FailureReason::TooLarge)(error),
        _ => because(FailureReason::SourceUnavailable)(error),
    })?;
    progress_store::put(job.id, FETCHED_PCT, &ctx.valkey).await;

    // ── chunking ────────────────────────────────────────────────────────────
    advance(job, JobStage::Chunking, ctx).await?;
    let chunks: Vec<Chunk> = tokio::task::spawn_blocking(move || {
        files.iter().flat_map(code_chunker::chunk_file).collect()
    })
    .await
    .map_err(|error| because(FailureReason::Internal)(AppError::internal(error)))?;

    if chunks.is_empty() {
        return Err(FailureReason::NothingToIndex);
    }
    if chunks.len() > indexing.max_chunks {
        tracing::warn!(
            chunks = chunks.len(),
            limit = indexing.max_chunks,
            "repository over chunk limit"
        );
        return Err(FailureReason::TooLarge);
    }
    progress_store::put(job.id, CHUNKED_PCT, &ctx.valkey).await;

    // ── embedding (stored batch by batch) ───────────────────────────────────
    advance(job, JobStage::Embedding, ctx).await?;
    vector_store::ensure_collection(
        &indexing.qdrant,
        &indexing.collection,
        indexing.embedding_dimensions,
    )
    .await
    .map_err(because(FailureReason::StorageUnavailable))?;

    let embedder = Embedder {
        http: &indexing.http,
        api_key: &indexing.gemini_api_key,
        model: &indexing.embedding_model,
        dimensions: indexing.embedding_dimensions,
    };
    let generation = Generation {
        job_id: job.id,
        repository_id: job.repository_id,
        installation_id: job.installation_id,
        commit_sha: commit_sha.clone(),
    };

    let batches = chunks.len().div_ceil(MAX_BATCH);
    for (done, batch) in chunks.chunks(MAX_BATCH).enumerate() {
        if !job_repository::heartbeat(job.id, db)
            .await
            .map_err(because(FailureReason::Internal))?
        {
            return Ok(Outcome::Cancelled);
        }

        let inputs: Vec<String> = batch.iter().map(Chunk::embedding_input).collect();
        let vectors = embedder
            .embed(&inputs, TaskType::Document)
            .await
            .map_err(because(FailureReason::EmbeddingUnavailable))?;
        vector_store::upsert(
            &indexing.qdrant,
            &indexing.collection,
            &generation,
            batch,
            vectors,
        )
        .await
        .map_err(because(FailureReason::StorageUnavailable))?;

        progress_store::put(job.id, batch_pct(done + 1, batches), &ctx.valkey).await;
    }

    // ── storing: make the new generation live ───────────────────────────────
    advance(job, JobStage::Storing, ctx).await?;
    let live = job_repository::complete(job, &commit_sha, chunks.len(), db)
        .await
        .map_err(because(FailureReason::Internal))?;
    if !live {
        return Ok(Outcome::Cancelled);
    }

    if let Err(error) = vector_store::delete_other_generations(
        &indexing.qdrant,
        &indexing.collection,
        job.repository_id,
        job.id,
    )
    .await
    {
        // The new index is already live; stale points are invisible and the
        // next job retries the cleanup (ADR-010 Consequences).
        tracing::warn!(%error, "could not delete previous generations");
    }
    progress_store::put(job.id, 100, &ctx.valkey).await;

    Ok(Outcome::Completed {
        commit_sha,
        chunks: chunks.len(),
    })
}

async fn advance(job: &JobRecord, stage: JobStage, ctx: &AppContext) -> Result<(), FailureReason> {
    job_repository::set_stage(job.id, stage, &ctx.db)
        .await
        .map_err(because(FailureReason::Internal))
}

fn batch_pct(done: usize, total: usize) -> u8 {
    let span = usize::from(EMBEDDED_PCT - CHUNKED_PCT);
    let pct = usize::from(CHUNKED_PCT) + span * done / total.max(1);
    u8::try_from(pct).unwrap_or(EMBEDDED_PCT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_progress_runs_from_chunked_to_embedded() {
        assert_eq!(batch_pct(0, 4), CHUNKED_PCT);
        assert_eq!(batch_pct(4, 4), EMBEDDED_PCT);
        assert!(batch_pct(2, 4) > CHUNKED_PCT && batch_pct(2, 4) < EMBEDDED_PCT);
    }
}

// One job, start to finish: cloning -> chunking -> embedding -> storing.
//
// Errors are translated into a `FailureReason` here, at the stage they happen,
// because only here is it known what the user should be told. The upstream
// error is logged alongside.

use std::collections::HashMap;

use crate::{
    infrastructure::AppContext,
    modules::installations::{GetInstallationTokenQuery, handle_get_installation_token},
    shared_kernel::error::AppError,
};

use crate::modules::indexing::domain::chunk::Chunk;
use crate::modules::indexing::domain::job::{FailureReason, JobStage};
use crate::modules::indexing::infrastructure::gemini_embedder::{
    Embedder, MAX_BATCH, TaskType, batches,
};
use crate::modules::indexing::infrastructure::job_repository::{self, JobRecord};
use crate::modules::indexing::infrastructure::vector_store::{self, Embedded, Generation};
use crate::modules::indexing::infrastructure::{code_chunker, github_source, progress_store};

use super::keep_alive::KeepAlive;

pub(super) enum Outcome {
    Completed {
        commit_sha: String,
        chunks: usize,
        /// Chunks whose vector was copied from the index this one replaces.
        reused: usize,
    },
    /// This attempt lost its lease mid-run: an uninstall cancelled the job, or
    /// recovery gave it to a newer attempt. Nothing it wrote is live.
    Lost,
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
    let lease = job.lease();
    let _renewing = KeepAlive::start(lease, db.clone(), indexing.stale_after / 3);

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

    // A retry indexes the commit the first attempt chose, so anything a lost
    // attempt still writes lands on the same point ids with the same content.
    let commit_sha = match &job.commit_sha {
        Some(sha) => sha.clone(),
        None => {
            let sha =
                github_source::resolve_commit(&job.full_name, &job.git_ref, &token, &indexing.http)
                    .await
                    .map_err(|error| match error {
                        AppError::NotFound { resource: "branch" } => {
                            because(FailureReason::BranchMissing)(error)
                        }
                        _ => because(FailureReason::SourceUnavailable)(error),
                    })?;
            if !job_repository::set_commit(lease, &sha, db)
                .await
                .map_err(because(FailureReason::Internal))?
            {
                return Ok(Outcome::Lost);
            }
            sha
        }
    };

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
    if !advance(job, JobStage::Chunking, ctx).await? {
        return Ok(Outcome::Lost);
    }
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
    if !advance(job, JobStage::Embedding, ctx).await? {
        return Ok(Outcome::Lost);
    }
    vector_store::ensure_collection(
        &indexing.qdrant,
        &indexing.collection,
        indexing.embedding_dimensions,
    )
    .await
    .map_err(because(FailureReason::StorageUnavailable))?;
    // A retry starts from an empty generation: chunks an earlier attempt wrote
    // that this one would not (a file since skipped) must not go live with it.
    vector_store::delete_generation(&indexing.qdrant, &indexing.collection, job.id)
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

    // Every chunk still goes into the new generation, but one whose content
    // the live index already embedded gets a copy of that vector instead of a
    // Gemini call (ADR-010 decision 3). Copies are written first and need no
    // quota; the rest are embedded in batches as large as the token budget
    // allows, since both requests and tokens are limited.
    let known = known_vectors(job, ctx).await;
    let (copied, fresh): (Vec<_>, Vec<_>) = chunks
        .iter()
        .map(|chunk| {
            let hash = chunk.content_hash(&indexing.embedding_model, indexing.embedding_dimensions);
            (chunk, hash)
        })
        .partition(|(_, hash)| known.contains_key(hash));

    let mut stored = 0;
    let fresh_batches = batches(&fresh, indexing.embedding_batch_tokens, |(c, _)| {
        c.embedding_input().len()
    });
    for batch in copied.chunks(MAX_BATCH).chain(fresh_batches) {
        if !job_repository::heartbeat(lease, db)
            .await
            .map_err(because(FailureReason::Internal))?
        {
            return Ok(Outcome::Lost);
        }

        let reusable: Option<Vec<Vec<f32>>> = batch
            .iter()
            .map(|(_, hash)| known.get(hash).cloned())
            .collect();
        let vectors = match reusable {
            Some(vectors) => vectors,
            None => {
                let inputs: Vec<String> = batch.iter().map(|(c, _)| c.embedding_input()).collect();
                embedder
                    .embed(&inputs, TaskType::Document)
                    .await
                    .map_err(|e| match e {
                        AppError::RateLimited { .. } => because(FailureReason::EmbeddingQuota)(e),
                        _ => because(FailureReason::EmbeddingUnavailable)(e),
                    })?
            }
        };
        let embedded = batch
            .iter()
            .zip(vectors)
            .map(|((chunk, hash), vector)| Embedded {
                chunk,
                content_hash: hash,
                vector,
            })
            .collect();
        vector_store::upsert(
            &indexing.qdrant,
            &indexing.collection,
            &generation,
            embedded,
        )
        .await
        .map_err(because(FailureReason::StorageUnavailable))?;

        stored += batch.len();
        progress_store::put(job.id, batch_pct(stored, chunks.len()), &ctx.valkey).await;
    }

    // ── storing: make the new generation live ───────────────────────────────
    if !advance(job, JobStage::Storing, ctx).await? {
        return Ok(Outcome::Lost);
    }
    let live = job_repository::complete(job, &commit_sha, chunks.len(), copied.len(), db)
        .await
        .map_err(because(FailureReason::Internal))?;
    if !live {
        return Ok(Outcome::Lost);
    }

    if let Err(error) = vector_store::delete_other_generations(
        &indexing.qdrant,
        &indexing.collection,
        job.repository_id,
        &[job.id],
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
        reused: copied.len(),
    })
}

/// Vectors already paid for, by content hash: the live index's, and what the
/// last failed job embedded before it stopped, so a repository larger than a
/// day's quota still finishes over several days. Whatever cannot be read is
/// embedded again, which costs quota but is never wrong.
async fn known_vectors(job: &JobRecord, ctx: &AppContext) -> HashMap<String, Vec<f32>> {
    let live = job_repository::current_generations(&[job.repository_id.0], &ctx.db)
        .await
        .map(|live| live.into_iter().next().map(|(_, live_job)| live_job));
    let failed = job_repository::latest_failed(job.repository_id, &ctx.db).await;
    let mut known = HashMap::new();
    for source in [live, failed] {
        let source = match source {
            Ok(Some(source)) => source,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(%error, "could not find earlier vectors; embedding their chunks");
                continue;
            }
        };
        match vector_store::vectors_by_hash(&ctx.indexing.qdrant, &ctx.indexing.collection, source)
            .await
        {
            Ok(vectors) => known.extend(vectors),
            Err(error) => {
                tracing::warn!(%error, "could not read earlier vectors; embedding their chunks")
            }
        }
    }
    known
}

/// `false` when the lease is gone.
async fn advance(
    job: &JobRecord,
    stage: JobStage,
    ctx: &AppContext,
) -> Result<bool, FailureReason> {
    job_repository::set_stage(job.lease(), stage, &ctx.db)
        .await
        .map_err(because(FailureReason::Internal))
}

/// Progress once `done` of `total` chunks are stored.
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

// The job workers (ADR-010 decision 5): claim, run the pipeline, record the
// outcome, announce it. A fixed number of loops per process, each running one
// job at a time.

mod keep_alive;
mod pipeline;

use chrono::Utc;
use tokio::task::JoinHandle;
use tracing::Instrument;

use crate::{infrastructure::AppContext, shared_kernel::error::AppError};

use crate::modules::indexing::domain::events::{IndexingFailedEvent, RepoIndexedEvent};
use crate::modules::indexing::domain::job::JobStatus;
use crate::modules::indexing::infrastructure::job_repository::{self, JobRecord};
use crate::modules::indexing::infrastructure::vector_store;

use pipeline::Outcome;

pub(crate) async fn start(ctx: AppContext) -> Vec<JoinHandle<()>> {
    let indexing = &ctx.indexing;
    if let Err(error) = vector_store::ensure_collection(
        &indexing.qdrant,
        &indexing.collection,
        indexing.embedding_dimensions,
    )
    .await
    {
        // Not fatal: every job checks again before writing, so a Qdrant that
        // comes up later is picked up without a restart.
        tracing::error!(%error, "vector collection is not ready; jobs will retry it");
    }

    (0..indexing.workers)
        .map(|worker| {
            let ctx = ctx.clone();
            tokio::spawn(work(ctx).instrument(tracing::info_span!("indexing_worker", worker)))
        })
        .collect()
}

async fn work(ctx: AppContext) {
    let idle = ctx.indexing.poll_interval;
    loop {
        match next(&ctx).await {
            Ok(Some(job)) => process(job, &ctx).await,
            Ok(None) => tokio::time::sleep(idle).await,
            Err(error) => {
                tracing::warn!(%error, "could not claim an index job");
                tokio::time::sleep(idle).await;
            }
        }
    }
}

async fn next(ctx: &AppContext) -> Result<Option<JobRecord>, AppError> {
    let recovered =
        job_repository::recover_stale(ctx.indexing.stale_after.as_secs_f64(), &ctx.db).await?;
    if recovered > 0 {
        tracing::warn!(
            recovered,
            "re-queued or failed index jobs whose worker went silent"
        );
    }
    job_repository::claim_next(&ctx.db).await
}

#[tracing::instrument(skip_all, fields(job_id = %job.id, repository = %job.full_name))]
async fn process(job: JobRecord, ctx: &AppContext) {
    match pipeline::run(&job, ctx).await {
        Ok(Outcome::Completed {
            commit_sha,
            chunks,
            reused,
        }) => {
            tracing::info!(%commit_sha, chunks, reused, "repository indexed");
            ctx.events
                .publish(RepoIndexedEvent::new(
                    job.repository_id,
                    commit_sha,
                    chunks,
                    Utc::now(),
                ))
                .await;
        }
        Ok(Outcome::Lost) => settle_lost(&job, ctx).await,
        Err(reason) => match job_repository::fail(job.lease(), reason, &ctx.db).await {
            Ok(true) => {
                tracing::warn!(%reason, "index job failed");
                keep_for_reuse(&job, ctx).await;
                ctx.events
                    .publish(IndexingFailedEvent::new(job.repository_id, Utc::now()))
                    .await;
            }
            Ok(false) => settle_lost(&job, ctx).await,
            // Still running as far as the database knows; recovery re-queues
            // or fails it, and the next attempt clears the generation.
            Err(error) => tracing::error!(%error, %reason, "could not record the job failure"),
        },
    }
}

/// The job is no longer this attempt's. Its vectors are discarded only when no
/// attempt will finish it; a newer attempt is writing to the same generation.
async fn settle_lost(job: &JobRecord, ctx: &AppContext) {
    match job_repository::status(job.id, &ctx.db).await {
        Ok(Some(JobStatus::Cancelled | JobStatus::Failed)) => {
            tracing::info!("job was stopped while running; discarding its vectors");
            discard(job, ctx).await;
        }
        Ok(_) => tracing::warn!("a newer attempt took over this job; leaving its vectors"),
        Err(error) => tracing::warn!(%error, "could not read the status of a lost job"),
    }
}

/// A failed job's vectors are valid, being keyed by what was embedded, so they
/// stay for the next job to copy. Older leftovers go: the next job copies from
/// the live index and the latest failure only. Invisible to retrieval, and the
/// next successful job deletes them all.
async fn keep_for_reuse(job: &JobRecord, ctx: &AppContext) {
    let indexing = &ctx.indexing;
    let mut keep = vec![job.id];
    match job_repository::current_generations(&[job.repository_id.0], &ctx.db).await {
        Ok(live) => keep.extend(live.into_iter().map(|(_, live_job)| live_job)),
        Err(error) => {
            tracing::warn!(%error, "could not find the live index; leaving older vectors");
            return;
        }
    }
    if let Err(error) = vector_store::delete_other_generations(
        &indexing.qdrant,
        &indexing.collection,
        job.repository_id,
        &keep,
    )
    .await
    {
        tracing::warn!(%error, "could not delete older failed generations");
    }
}

/// Best effort: a generation that is not current is invisible to retrieval,
/// and the next successful job for the repository deletes it regardless.
async fn discard(job: &JobRecord, ctx: &AppContext) {
    let indexing = &ctx.indexing;
    if let Err(error) =
        vector_store::delete_generation(&indexing.qdrant, &indexing.collection, job.id).await
    {
        tracing::warn!(%error, "could not delete a discarded generation's vectors");
    }
}

// Where each indexed branch is now, and catching up the indexes set to follow
// theirs (ADR-010 decision 6). A push webhook reports a move the moment it
// happens; this sweep is the fallback for deliveries that never arrive, the
// on-demand check behind "refresh", and the loop that re-indexes.

use std::collections::HashMap;

use chrono::{TimeDelta, Utc};
use secrecy::SecretString;
use tokio::task::{JoinError, JoinSet};

use crate::{
    infrastructure::AppContext,
    modules::installations::{GetInstallationTokenQuery, handle_get_installation_token},
    shared_kernel::{error::AppError, types::InstallationId},
};

use crate::modules::indexing::api::{BranchChoice, IndexRepoCommand};
use crate::modules::indexing::application::commands::index_repo;
use crate::modules::indexing::domain::{branch, job::ReindexPolicy};
use crate::modules::indexing::infrastructure::github_source;
use crate::modules::indexing::infrastructure::job_repository::{self, HeadCheck};

/// How many repositories one sweep tick checks. A GitHub request each, so the
/// tick stays well inside the installation's rate limit.
const SWEEP_BATCH: i64 = 20;

/// GitHub requests in flight at once. A refresh of fifty repositories then
/// takes a few round trips rather than fifty, without bursting past GitHub's
/// secondary rate limit on concurrent requests.
const CONCURRENT_CHECKS: usize = 8;

/// Resolves each branch head and stores it. Returns how many were checked and
/// how many have moved past their index. One failure is logged and skipped;
/// the next interval retries it.
pub(crate) async fn check(checks: Vec<HeadCheck>, ctx: &AppContext) -> (usize, usize) {
    let mut tokens: HashMap<InstallationId, Option<SecretString>> = HashMap::new();
    let mut running = JoinSet::new();
    let (mut checked, mut behind) = (0, 0);
    let mut tally = |outcome: Result<Option<bool>, JoinError>| {
        if let Ok(Some(moved)) = outcome {
            checked += 1;
            behind += usize::from(moved);
        }
    };

    for check in checks {
        let token = match tokens.get(&check.installation_id) {
            Some(token) => token.clone(),
            None => {
                let token = handle_get_installation_token(
                    GetInstallationTokenQuery {
                        installation_id: check.installation_id,
                    },
                    ctx,
                )
                .await
                .map(|t| t.token)
                .inspect_err(|error| tracing::warn!(%error, "no token for a head check"))
                .ok();
                tokens.insert(check.installation_id, token.clone());
                token
            }
        };
        let Some(token) = token else { continue };

        if running.len() >= CONCURRENT_CHECKS
            && let Some(outcome) = running.join_next().await
        {
            tally(outcome);
        }
        let ctx = ctx.clone();
        running.spawn(async move {
            head_of(&check, &token, &ctx)
                .await
                .inspect_err(|error| {
                    tracing::warn!(
                        %error,
                        repository = %check.full_name,
                        "could not check where the indexed branch is"
                    )
                })
                .ok()
        });
    }
    while let Some(outcome) = running.join_next().await {
        tally(outcome);
    }
    (checked, behind)
}

/// `true` when the branch has moved past the live index.
async fn head_of(
    check: &HeadCheck,
    token: &SecretString,
    ctx: &AppContext,
) -> Result<bool, AppError> {
    let head =
        github_source::resolve_commit(&check.full_name, &check.git_ref, token, &ctx.indexing.http)
            .await?;
    job_repository::record_head(check.repository_id, &head, &ctx.db).await?;
    Ok(check.commit_sha != head)
}

/// Queues a job for each index that follows its branch and is due one. It
/// compares where each branch is with what is indexed on every tick, rather
/// than reacting to pushes, so a lost delivery or a push during a job is
/// caught up all the same. The one-active-job rule dedupes against a person
/// asking at the same moment; the job reads the branch when it runs.
async fn reindex_behind(policy: ReindexPolicy, ctx: &AppContext) {
    let candidates = match job_repository::reindex_candidates(&ctx.db).await {
        Ok(candidates) => candidates,
        Err(error) => {
            tracing::warn!(%error, "could not find indexes to catch up");
            return;
        }
    };
    let now = Utc::now();
    for candidate in candidates.into_iter().filter(|c| policy.due(c.lag, now)) {
        let repository = candidate.full_name.0.clone();
        let queued = index_repo::run(
            IndexRepoCommand {
                repository_id: candidate.repository_id,
                installation_id: candidate.installation_id,
                repo_full_name: candidate.full_name,
                branch: branch::named(&candidate.git_ref)
                    .map_or(BranchChoice::Default, BranchChoice::Named),
                requested_by: None,
            },
            &ctx.db,
        )
        .await;
        match queued {
            Ok(job) => {
                tracing::info!(%repository, job_id = %job.job_id, "branch moved; re-index queued")
            }
            Err(error) => tracing::warn!(%error, %repository, "could not queue a re-index"),
        }
    }
}

/// Every minute, checks the live indexes not checked for an interval, then
/// catches up the ones set to follow their branch.
pub(crate) async fn sweep(ctx: AppContext) {
    let tick = std::time::Duration::from_secs(60);
    let interval = ctx.indexing.head_check_interval.as_secs_f64();
    let policy = ReindexPolicy {
        quiet: TimeDelta::from_std(ctx.indexing.auto_reindex_quiet).unwrap_or(TimeDelta::MAX),
        max_wait: TimeDelta::from_std(ctx.indexing.auto_reindex_max_wait).unwrap_or(TimeDelta::MAX),
    };
    loop {
        match job_repository::claim_head_checks(interval, SWEEP_BATCH, &ctx.db).await {
            Ok(due) if !due.is_empty() => {
                let (checked, behind) = check(due, &ctx).await;
                tracing::info!(checked, behind, "checked indexed branch heads");
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "could not claim head checks"),
        }
        reindex_behind(policy, &ctx).await;
        tokio::time::sleep(tick).await;
    }
}

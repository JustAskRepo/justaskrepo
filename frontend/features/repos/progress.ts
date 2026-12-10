import type { JobStage, RepoStatus, RepoSummary } from "@/types/api";

/** What a repository's latest index job is doing, as last read. */
export interface JobProgress {
  stage: JobStage | null;
  /** 0–100 once the job runs; null while it waits for a worker. */
  pct: number | null;
  /** Set once it succeeds: chunks stored, and how many kept their vector. */
  chunks: number | null;
  reused: number | null;
}

export function progressOf(status: RepoStatus): JobProgress {
  const job = status.last_index_job;
  return {
    stage: job?.current_stage ?? null,
    pct: job?.pct ?? null,
    chunks: job?.chunk_count ?? null,
    reused: job?.reused_count ?? null,
  };
}

/**
 * The list with each polled repository's index fields taken from its status.
 * Returns the same array when nothing changed, so a poll that learns nothing
 * re-renders nothing.
 */
export function withStatuses(repos: RepoSummary[], statuses: RepoStatus[]): RepoSummary[] {
  const byId = new Map(statuses.map((s) => [s.repository_id, s]));
  let changed = false;
  const next = repos.map((repo) => {
    const s = byId.get(repo.repository_id);
    if (
      !s ||
      (repo.current_index_status === s.current_index_status &&
        repo.last_indexed_commit_sha === s.last_indexed_commit_sha &&
        repo.head_commit_sha === s.head_commit_sha &&
        repo.last_indexed_at === s.last_indexed_at &&
        repo.auto_reindex === s.auto_reindex &&
        repo.indexed_branch === s.indexed_branch)
    ) {
      return repo;
    }
    changed = true;
    return {
      ...repo,
      current_index_status: s.current_index_status,
      last_indexed_commit_sha: s.last_indexed_commit_sha,
      head_commit_sha: s.head_commit_sha,
      last_indexed_at: s.last_indexed_at,
      auto_reindex: s.auto_reindex,
      indexed_branch: s.indexed_branch,
    };
  });
  return changed ? next : repos;
}

/** "19 of 19 chunks reused", or "19 chunks embedded" when none were. */
export function countsLabel({ chunks, reused }: JobProgress): string | null {
  if (chunks === null) return null;
  return reused ? `${reused} of ${chunks} chunks reused` : `${chunks} chunks embedded`;
}

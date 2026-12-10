import RepoStatusBadge from "@/features/repos/RepoStatusBadge";
import { type JobProgress, countsLabel } from "@/features/repos/progress";
import { isActive, stageLabel } from "@/features/repos/status";
import { shortSha, timeAgo } from "@/lib/format";
import type { RepoSummary } from "@/types/api";

/** A job's stage and, once it runs, how far through it is. */
function JobBar({ name, progress }: { name: string; progress?: JobProgress }) {
  const pct = progress?.pct ?? null;
  const stage = stageLabel(progress?.stage ?? null);
  return (
    <span className="flex items-center gap-3">
      {pct === null ? (
        <span className="progress-track block h-1 flex-1" role="progressbar" aria-label={`Indexing ${name}`} aria-valuetext={stage} />
      ) : (
        <span
          className="block h-1 flex-1 overflow-hidden rounded-full bg-white/[0.07]"
          role="progressbar"
          aria-label={`Indexing ${name}`}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={pct}
          aria-valuetext={`${stage}, ${pct}%`}
        >
          <span
            className="block h-full rounded-full bg-linear-to-r from-accent-2 to-accent transition-[width] duration-500 motion-reduce:transition-none"
            style={{ width: `${pct}%` }}
          />
        </span>
      )}
      {/* Hidden from assistive tech: the bar's value text says the same without a re-read every poll. */}
      <span className="shrink-0 text-xs tabular-nums text-muted" aria-hidden="true">
        {pct === null ? stage : `${stage} · ${pct}%`}
      </span>
    </span>
  );
}

/**
 * Repositories inside an agent reply. Rows read from the live list, so a
 * "queued" row turns into "indexed" in place as polling catches up, showing
 * the job's stage and percentage while it runs. Picking a row focuses the
 * conversation on that repository.
 */
export default function RepoRows({
  repos,
  progress,
  onPick,
}: {
  repos: RepoSummary[];
  progress: Record<string, JobProgress>;
  onPick: (repoId: string) => void;
}) {
  if (repos.length === 0) {
    return <p className="text-sm text-muted">Those repositories are no longer connected.</p>;
  }

  return (
    <ul className="divide-y divide-white/8 overflow-hidden rounded-xl border border-white/8 bg-white/[0.02]">
      {repos.map((repo) => {
        const busy = isActive(repo.current_index_status);
        const job = progress[repo.repository_id];
        const counts = job && countsLabel(job);
        return (
          <li key={repo.repository_id}>
            <button
              type="button"
              onClick={() => onPick(repo.repository_id)}
              title={`Focus on ${repo.full_name}`}
              className="flex w-full flex-col gap-2 px-4 py-3 text-left transition-colors hover:bg-white/[0.04]
                focus-visible:bg-white/[0.04] focus-visible:outline-none"
            >
              <span className="flex items-center justify-between gap-3">
                <span className="min-w-0 truncate text-sm">
                  <span className="text-muted">{repo.owner_login}/</span>
                  <span className="font-medium text-ink">{repo.name}</span>
                </span>
                <RepoStatusBadge status={repo.current_index_status} />
              </span>
              {busy ? (
                <JobBar name={repo.full_name} progress={job} />
              ) : repo.current_index_status === "stale" ? (
                <span className="text-xs text-muted">
                  {repo.indexed_branch ?? repo.default_branch} moved to <span className="font-mono">{shortSha(repo.head_commit_sha)}</span> · index
                  is at <span className="font-mono">{shortSha(repo.last_indexed_commit_sha)}</span>
                  {repo.auto_reindex && " · catching up on its own"}
                </span>
              ) : (
                <span className="text-xs text-muted">
                  {repo.indexed_branch ?? repo.default_branch} · indexed {timeAgo(repo.last_indexed_at)}
                  {counts && ` · ${counts}`}
                  {repo.auto_reindex && " · keeps itself current"}
                </span>
              )}
            </button>
          </li>
        );
      })}
    </ul>
  );
}

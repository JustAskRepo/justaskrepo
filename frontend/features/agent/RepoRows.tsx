import RepoStatusBadge from "@/features/repos/RepoStatusBadge";
import { isActive } from "@/features/repos/status";
import { shortSha, timeAgo } from "@/lib/format";
import type { RepoSummary } from "@/types/api";

/**
 * Repositories inside an agent reply. Rows read from the live list, so a
 * "queued" row turns into "indexed" in place as polling catches up. Picking a
 * row focuses the conversation on that repository.
 */
export default function RepoRows({
  repos,
  onPick,
}: {
  repos: RepoSummary[];
  onPick: (repoId: string) => void;
}) {
  if (repos.length === 0) {
    return <p className="text-sm text-muted">Those repositories are no longer connected.</p>;
  }

  return (
    <ul className="divide-y divide-white/8 overflow-hidden rounded-xl border border-white/8 bg-white/[0.02]">
      {repos.map((repo) => {
        const busy = isActive(repo.current_index_status);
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
                <span className="progress-track block h-1" role="progressbar" aria-label={`Indexing ${repo.full_name}`} />
              ) : repo.current_index_status === "stale" ? (
                <span className="text-xs text-muted">
                  {repo.default_branch} moved to <span className="font-mono">{shortSha(repo.head_commit_sha)}</span> · index
                  is at <span className="font-mono">{shortSha(repo.last_indexed_commit_sha)}</span>
                </span>
              ) : (
                <span className="text-xs text-muted">
                  {repo.default_branch} · indexed {timeAgo(repo.last_indexed_at)}
                </span>
              )}
            </button>
          </li>
        );
      })}
    </ul>
  );
}

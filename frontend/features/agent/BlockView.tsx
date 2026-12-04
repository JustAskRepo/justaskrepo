import GitHubButton from "@/components/github-button";
import InstallAppButton from "@/components/install-app-button";
import RepoRows from "@/features/agent/RepoRows";
import type { Block } from "@/features/agent/types";
import type { RepoSummary } from "@/types/api";

export interface BlockHandlers {
  onPick: (repoId: string) => void;
  onDecide: (accept: boolean) => void;
}

/** One piece of an agent reply. Buttons appear only where a prompt can't act. */
export default function BlockView({
  block,
  repos,
  onPick,
  onDecide,
}: { block: Block; repos: RepoSummary[] } & BlockHandlers) {
  const pick = (ids: string[]) => repos.filter((r) => ids.includes(r.repository_id));

  switch (block.type) {
    case "text":
      return <p className="text-pretty leading-relaxed text-ink">{block.text}</p>;

    case "repos":
    case "progress":
      return <RepoRows repos={pick(block.repoIds)} onPick={onPick} />;

    case "connect":
      return block.target === "signin" ? (
        <GitHubButton size="sm" />
      ) : (
        <InstallAppButton label="Install on GitHub" size="sm" />
      );

    case "confirm":
      return (
        <div className="rounded-xl border border-warn/25 bg-warn/[0.06] px-4 py-3">
          <p className="text-sm text-ink">{block.prompt}</p>
          {block.state === "pending" ? (
            <div className="mt-3 flex gap-2">
              <button
                type="button"
                onClick={() => onDecide(true)}
                className="rounded-full bg-ink px-3.5 py-1.5 text-xs font-semibold text-bg hover:bg-white
                  focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent-2"
              >
                Re-index
              </button>
              <button
                type="button"
                onClick={() => onDecide(false)}
                className="rounded-full border border-white/12 px-3.5 py-1.5 text-xs text-muted hover:text-ink
                  focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent-2"
              >
                Cancel
              </button>
            </div>
          ) : (
            <p className="mt-2 text-xs text-muted">{block.state === "accepted" ? "Confirmed" : "Cancelled"}</p>
          )}
        </div>
      );

    case "error":
      return (
        <div role="alert" className="rounded-xl border border-danger/25 bg-danger/[0.06] px-4 py-3">
          <p className="text-sm font-medium text-danger">{block.error.title}</p>
          <p className="mt-1 text-sm text-muted">{block.error.body}</p>
        </div>
      );

    case "unanswered": {
      const repo = repos.find((r) => r.repository_id === block.repoId);
      return (
        <p className="text-pretty leading-relaxed text-muted">
          I can&apos;t answer questions about {repo ? <span className="text-ink">{repo.full_name}</span> : "this repository"}{" "}
          yet. The chat service isn&apos;t live on the server, so the answer will stream in here once it is.
        </p>
      );
    }
  }
}

import GitHubButton from "@/components/github-button";
import InstallAppButton from "@/components/install-app-button";
import Answer from "@/features/agent/Answer";
import RepoRows from "@/features/agent/RepoRows";
import type { JobProgress } from "@/features/repos/progress";
import { timeAgo } from "@/lib/format";
import type { Block } from "@/features/agent/types";
import type { RepoSummary } from "@/types/api";

export interface BlockHandlers {
  onPick: (repoId: string) => void;
  onDecide: (accept: boolean) => void;
  onOpenConversation: (id: string) => void;
}

/** One piece of an agent reply. Buttons appear only where a prompt can't act. */
export default function BlockView({
  block,
  repos,
  progress,
  onPick,
  onDecide,
  onOpenConversation,
}: { block: Block; repos: RepoSummary[]; progress: Record<string, JobProgress> } & BlockHandlers) {
  const pick = (ids: string[]) => repos.filter((r) => ids.includes(r.repository_id));

  switch (block.type) {
    case "text":
      return <p className="text-pretty leading-relaxed text-ink">{block.text}</p>;

    case "repos":
    case "progress":
      return <RepoRows repos={pick(block.repoIds)} progress={progress} onPick={onPick} />;

    case "connect":
      return block.target === "signin" ? (
        <GitHubButton size="sm" />
      ) : (
        <InstallAppButton label="Install on GitHub" size="sm" repository={block.repository} />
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
                {block.action}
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
          <details className="mt-2 text-xs text-faint">
            <summary className="cursor-pointer select-none hover:text-muted">Technical details</summary>
            <code className="mt-1 block break-all font-mono">{block.error.detail}</code>
          </details>
        </div>
      );

    case "answer":
      return (
        <Answer text={block.text} citations={block.citations} state={block.state} error={block.error} note={block.note} />
      );

    case "conversations":
      if (block.items.length === 0) return <p className="text-sm text-muted">No conversations left.</p>;
      return (
        <ul className="divide-y divide-white/8 overflow-hidden rounded-xl border border-white/8 bg-white/[0.02]">
          {block.items.map((c) => (
            <li key={c.id}>
              <button
                type="button"
                onClick={() => onOpenConversation(c.id)}
                className="flex w-full flex-col gap-1 px-4 py-3 text-left transition-colors hover:bg-white/[0.04]
                  focus-visible:bg-white/[0.04] focus-visible:outline-none"
              >
                <span className="truncate text-sm font-medium text-ink">{c.title}</span>
                <span className="truncate text-xs text-muted">
                  {c.repositories.join(", ")} · {timeAgo(c.updated_at)}
                </span>
              </button>
            </li>
          ))}
        </ul>
      );
  }
}

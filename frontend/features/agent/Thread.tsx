"use client";

import { useEffect, useRef } from "react";
import BlockView from "@/features/agent/BlockView";
import type { Intent, Turn } from "@/features/agent/types";
import type { JobProgress } from "@/features/repos/progress";
import type { RepoSummary } from "@/types/api";

function Thinking() {
  return (
    <span className="inline-flex gap-1" role="status" aria-label="Working">
      {[0, 150, 300].map((delay) => (
        <span key={delay} className="h-1.5 w-1.5 animate-pulse rounded-full bg-muted" style={{ animationDelay: `${delay}ms` }} />
      ))}
    </span>
  );
}

export default function Thread({
  turns,
  repos,
  progress,
  onPick,
  onDecide,
  onOpenConversation,
}: {
  turns: Turn[];
  repos: RepoSummary[];
  progress: Record<string, JobProgress>;
  onPick: (repoId: string) => void;
  onOpenConversation: (id: string) => void;
  onDecide: (turnId: string, index: number, then: Intent, accept: boolean) => void;
}) {
  const endRef = useRef<HTMLLIElement>(null);
  const last = turns.at(-1);

  useEffect(() => {
    endRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
  }, [turns.length, last]);

  const nameOf = (id: string | null) => repos.find((r) => r.repository_id === id)?.name;

  return (
    <ol className="flex flex-col gap-6" aria-live="polite">
      {turns.map((turn) =>
        turn.role === "user" ? (
          <li key={turn.id} className="pop flex flex-col items-end gap-1">
            {nameOf(turn.repoId) && <span className="text-[11px] text-faint">@{nameOf(turn.repoId)}</span>}
            <p className="max-w-[80%] whitespace-pre-wrap rounded-2xl rounded-br-md bg-white/[0.06] px-4 py-2.5 text-sm text-ink">
              {turn.text}
            </p>
          </li>
        ) : (
          <li key={turn.id} className="pop flex flex-col gap-3">
            {turn.busy ? (
              <Thinking />
            ) : (
              turn.blocks.map((block, i) => (
                <BlockView
                  key={i}
                  block={block}
                  repos={repos}
                  progress={progress}
                  onPick={onPick}
                  onOpenConversation={onOpenConversation}
                  onDecide={(accept) =>
                    block.type === "confirm" && onDecide(turn.id, i, block.then, accept)
                  }
                />
              ))
            )}
          </li>
        ),
      )}
      <li ref={endRef} aria-hidden="true" />
    </ol>
  );
}

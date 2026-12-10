"use client";

import { useEffect, useRef } from "react";
import BlockView from "@/features/agent/BlockView";
import { focusPrompt } from "@/features/agent/PromptBar";
import type { Intent, Turn } from "@/features/agent/types";
import type { JobProgress } from "@/features/repos/progress";
import type { RepoSummary } from "@/types/api";

/** How close to the bottom still counts as following along. */
const FOLLOW_PX = 120;

/** Whether a turn is still being written, so assistive tech waits for it. */
const writing = (turn: Turn) =>
  turn.role === "agent" &&
  (turn.busy || turn.blocks.some((b) => b.type === "answer" && (b.state === "waiting" || b.state === "streaming")));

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
  /** Whether the reader is at the bottom, and so wants to follow what is written. */
  const pinned = useRef(true);
  const last = turns.at(-1);

  useEffect(() => {
    const scroller = endRef.current?.closest("main");
    if (!scroller) return;
    const onScroll = () => {
      pinned.current = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < FOLLOW_PX;
    };
    scroller.addEventListener("scroll", onScroll, { passive: true });
    return () => scroller.removeEventListener("scroll", onScroll);
  }, []);

  useEffect(() => {
    // A new prompt always brings the view down; a growing answer only when
    // the reader hasn't scrolled up to read something else.
    if (last?.role === "user") pinned.current = true;
    if (!pinned.current) return;
    const still = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    endRef.current?.scrollIntoView({ behavior: still ? "auto" : "smooth", block: "end" });
  }, [turns.length, last]);

  const lastAnswer = turns
    .flatMap((t) => (t.role === "agent" ? t.blocks : []))
    .findLast((b) => b.type === "answer");
  const announcement =
    lastAnswer?.type !== "answer" ? "" : lastAnswer.state === "done" ? "Answer ready" : lastAnswer.state === "failed" ? "Answer failed" : "";

  const nameOf = (id: string | null) => repos.find((r) => r.repository_id === id)?.name;

  return (
    <>
      {/* Announced once an answer settles; the log itself stays quiet while tokens arrive. */}
      <p className="sr-only" role="status">
        {announcement}
      </p>
      <ol className="flex flex-col gap-6" role="log" aria-label="Conversation">
        {turns.map((turn) =>
          turn.role === "user" ? (
            <li key={turn.id} className="pop flex flex-col items-end gap-1">
              {nameOf(turn.repoId) && <span className="text-[11px] text-faint">@{nameOf(turn.repoId)}</span>}
              <p className="max-w-[80%] whitespace-pre-wrap rounded-2xl rounded-br-md bg-white/[0.06] px-4 py-2.5 text-sm text-ink">
                {turn.text}
              </p>
            </li>
          ) : (
            <li key={turn.id} className="pop flex flex-col gap-3" aria-busy={writing(turn)}>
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
                    onOpenConversation={(id) => {
                      onOpenConversation(id);
                      focusPrompt();
                    }}
                    onDecide={(accept) => {
                      if (block.type !== "confirm") return;
                      onDecide(turn.id, i, block.then, accept);
                      focusPrompt();
                    }}
                  />
                ))
              )}
            </li>
          ),
        )}
        <li ref={endRef} aria-hidden="true" />
      </ol>
    </>
  );
}

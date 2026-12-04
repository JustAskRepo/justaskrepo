"use client";

import { useCallback, useReducer, useState } from "react";
import { ApiError, startIndexing } from "@/lib/api-client";
import { describeError } from "@/lib/errors";
import { matchesFilter, parseIntent } from "@/features/agent/intents";
import type { Block, Intent, Turn } from "@/features/agent/types";
import type { RepoSummary } from "@/types/api";

type Action =
  | { type: "push"; turn: Turn }
  | { type: "settle"; id: string; blocks: Block[] }
  | { type: "decide"; id: string; index: number; state: "accepted" | "declined" };

function reducer(turns: Turn[], action: Action): Turn[] {
  switch (action.type) {
    case "push":
      return [...turns, action.turn];
    case "settle":
      return turns.map((t) =>
        t.id === action.id && t.role === "agent" ? { ...t, blocks: action.blocks, busy: false } : t,
      );
    case "decide":
      return turns.map((t) =>
        t.id === action.id && t.role === "agent"
          ? {
              ...t,
              blocks: t.blocks.map((b, i) =>
                i === action.index && b.type === "confirm" ? { ...b, state: action.state } : b,
              ),
            }
          : t,
      );
  }
}

const HELP =
  "Tell me what you want in plain words. I can list your repositories and how current each index is, queue indexing, and add repositories through GitHub. Mention a repository with @ to focus on it.";

let seq = 0;
const nextId = () => `t${++seq}`;

const text = (t: string): Block => ({ type: "text", text: t });
const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;

export interface AgentDeps {
  repos: RepoSummary[] | null;
  reposError: Error | null;
  refresh: () => Promise<RepoSummary[] | null>;
}

/** Owns the thread and turns each prompt into an intent, then into a reply. */
export function useAgent({ repos, reposError, refresh }: AgentDeps) {
  const [turns, dispatch] = useReducer(reducer, []);
  const [contextRepoId, setContextRepoId] = useState<string | null>(null);

  const respond = useCallback(
    async (intent: Intent, all: RepoSummary[]): Promise<Block[]> => {
      const byId = (ids: string[]) => all.filter((r) => ids.includes(r.repository_id));

      switch (intent.kind) {
        case "help":
          return [text(HELP)];
        case "install":
          return [
            text("Repositories are added on GitHub. Install the app on the ones you want and they'll show up here."),
            { type: "connect", target: "install" },
          ];
        case "refresh": {
          const fresh = await refresh();
          return fresh
            ? [text(`Synced with GitHub. You have ${plural(fresh.length, "repository")}.`)]
            : [text("Couldn't reach GitHub just now. Try again in a moment.")];
        }
        case "list": {
          const ids = all.filter((r) => matchesFilter(r, intent.filter)).map((r) => r.repository_id);
          if (ids.length === 0) {
            return [text(intent.filter === "all" ? "You haven't connected any repositories yet." : "None of your repositories match that.")];
          }
          return [text(`${plural(ids.length, "repository")}:`), { type: "repos", repoIds: ids }];
        }
        case "status":
          return [{ type: "repos", repoIds: intent.repoIds }];
        case "ask":
          if (!intent.repoId) {
            return [text("Which repository is this about? Type @ to pick one.")];
          }
          return [{ type: "unanswered", repoId: intent.repoId, question: intent.question }];
        case "index": {
          const targets = byId(intent.repoIds);
          if (targets.length === 0) {
            return [text("Which repository should I index? Mention it with @.")];
          }
          const rebuilds = targets.some((r) => r.current_index_status === "indexed");
          if (!intent.confirmed && (targets.length > 1 || rebuilds)) {
            const what = targets.length > 1 ? plural(targets.length, "repository") : targets[0].full_name;
            return [{
              type: "confirm",
              prompt: `Re-index ${what}? This re-embeds the code and uses API quota.`,
              repoIds: intent.repoIds,
              state: "pending",
            }];
          }
          const results = await Promise.allSettled(targets.map((r) => startIndexing(r.repository_id)));
          void refresh();
          const queued = targets.filter((_, i) => results[i].status === "fulfilled").map((r) => r.repository_id);
          const failure = results.find((r): r is PromiseRejectedResult => r.status === "rejected");
          const blocks: Block[] = [];
          if (queued.length > 0) {
            blocks.push(text(`Queued ${plural(queued.length, "repository")}.`), { type: "progress", repoIds: queued });
          }
          if (failure) {
            const notLive = failure.reason instanceof ApiError && failure.reason.status === 404;
            blocks.push(
              notLive
                ? text("Indexing isn't live on the server yet, so nothing was queued.")
                : { type: "error", error: describeError(failure.reason) },
            );
          }
          return blocks;
        }
      }
    },
    [refresh],
  );

  const run = useCallback(
    async (intent: Intent) => {
      const id = nextId();
      dispatch({ type: "push", turn: { id, role: "agent", blocks: [], busy: true } });

      let blocks: Block[];
      if (!repos) {
        blocks =
          reposError && describeError(reposError).kind === "auth"
            ? [text("You're signed out."), { type: "connect", target: "signin" }]
            : reposError
              ? [{ type: "error", error: describeError(reposError) }]
              : [text("Still loading your repositories. Try again in a moment.")];
      } else {
        try {
          blocks = await respond(intent, repos);
        } catch (err) {
          blocks = [{ type: "error", error: describeError(err) }];
        }
      }
      dispatch({ type: "settle", id, blocks });
    },
    [repos, reposError, respond],
  );

  const submit = useCallback(
    (raw: string) => {
      const prompt = raw.trim();
      if (!prompt) return;
      dispatch({ type: "push", turn: { id: nextId(), role: "user", text: prompt, repoId: contextRepoId } });
      const intent = parseIntent(prompt, repos ?? [], contextRepoId);
      const focus =
        intent.kind === "ask" ? intent.repoId : "repoIds" in intent && intent.repoIds.length === 1 ? intent.repoIds[0] : null;
      if (focus) setContextRepoId(focus);
      void run(intent);
    },
    [contextRepoId, repos, run],
  );

  const decide = useCallback(
    (turnId: string, index: number, repoIds: string[], accept: boolean) => {
      dispatch({ type: "decide", id: turnId, index, state: accept ? "accepted" : "declined" });
      if (accept) void run({ kind: "index", repoIds, confirmed: true });
    },
    [run],
  );

  return { turns, submit, decide, contextRepoId, setContextRepoId };
}

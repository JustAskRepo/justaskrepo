"use client";

import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import {
  ApiError,
  deleteConversation,
  getConversation,
  listConversations,
  resolveIntent,
  sendChatMessage,
  startIndexing,
} from "@/lib/api-client";
import { openReplyStream } from "@/features/chat/stream";
import { describeError } from "@/lib/errors";
import { fromWire, matchesFilter, parseIntent } from "@/features/agent/intents";
import type { Block, Intent, Turn } from "@/features/agent/types";
import type { ChatFrame, ConversationDetail, RepoSummary } from "@/types/api";

type Action =
  | { type: "push"; turn: Turn }
  | { type: "replace"; turns: Turn[] }
  | { type: "keep"; id: string }
  | { type: "frame"; id: string; frame: ChatFrame }
  | { type: "settle"; id: string; blocks: Block[] }
  | { type: "decide"; id: string; index: number; state: "accepted" | "declined" };

function reducer(turns: Turn[], action: Action): Turn[] {
  switch (action.type) {
    case "push":
      return [...turns, action.turn];
    case "replace":
      return action.turns;
    case "keep":
      return turns.filter((t) => t.id === action.id);
    case "frame":
      return turns.map((t) =>
        t.id === action.id && t.role === "agent"
          ? { ...t, busy: false, blocks: t.blocks.map((b) => (b.type === "answer" ? applyFrame(b, action.frame) : b)) }
          : t,
      );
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

type AnswerBlock = Extract<Block, { type: "answer" }>;

/** Folds one stream frame into the answer it belongs to. */
function applyFrame(answer: AnswerBlock, frame: ChatFrame): AnswerBlock {
  switch (frame.type) {
    case "sources":
      return { ...answer, citations: frame.citations };
    case "token":
      return { ...answer, state: "streaming", text: answer.text + frame.delta };
    case "done":
      return { ...answer, state: "done" };
    case "error":
      return { ...answer, state: "failed", error: frame.message };
  }
}

/** A stored conversation as thread turns, so it reads like it was just asked. */
function toTurns(conversation: ConversationDetail): Turn[] {
  const single = conversation.repositories.length === 1 ? conversation.repositories[0].repository_id : null;
  return conversation.messages.map((m): Turn =>
    m.role === "user"
      ? { id: nextId(), role: "user", text: m.content, repoId: single }
      : {
          id: nextId(),
          role: "agent",
          busy: false,
          blocks: [
            {
              type: "answer",
              text: m.content,
              citations: m.citations,
              state: m.status === "complete" ? "done" : m.status === "failed" ? "failed" : "streaming",
              error:
                m.error ??
                (m.status === "pending" || m.status === "streaming" ? "Still being written. Open it again in a moment." : undefined),
            },
          ],
        },
  );
}

const sameSet = (a: string[], b: string[]) => a.length === b.length && a.every((x) => b.includes(x));

const HELP =
  "Ask anything about your code: mention a repository with @ and I'll answer from its index, with links to the exact lines. I can also list your repositories and how current each index is, queue indexing, add repositories through GitHub, show your past conversations (\"history\"), reopen or delete one by what it was about, and start a fresh one (\"new chat\").";

/** How long the backend router gets before the local parser answers instead. */
const ROUTER_DEADLINE_MS = 3500;

/** Unique across hot reloads and reopened conversations, unlike a counter. */
const nextId = () => crypto.randomUUID();

const text = (t: string): Block => ({ type: "text", text: t });
const plural = (n: number, word: string) =>
  `${n} ${n === 1 ? word : word.endsWith("y") ? `${word.slice(0, -1)}ies` : `${word}s`}`;

export interface AgentDeps {
  repos: RepoSummary[] | null;
  reposError: Error | null;
  refresh: () => Promise<RepoSummary[] | null>;
}

/** Owns the thread and turns each prompt into an intent, then into a reply. */
export function useAgent({ repos, reposError, refresh }: AgentDeps) {
  const [turns, dispatch] = useReducer(reducer, []);
  const [contextRepoId, setContextRepoId] = useState<string | null>(null);
  const conversation = useRef<{ id: string; repoIds: string[] } | null>(null);
  // Prompts can be sent before the repo list arrives; the reply acts on
  // whatever has arrived by the time it is ready, not on what the closure saw.
  const latest = useRef({ repos, reposError });
  useEffect(() => {
    latest.current = { repos, reposError };
  }, [repos, reposError]);
  const streams = useRef(new Set<() => void>());

  useEffect(() => {
    const open = streams.current;
    return () => open.forEach((close) => close());
  }, []);

  /** Sends the question, then streams the answer into turn `id`. */
  const ask = useCallback(
    async (id: string, intent: Extract<Intent, { kind: "ask" }>, all: RepoSummary[]): Promise<Block[] | null> => {
      const current = conversation.current;
      const repoIds = intent.repoIds.length > 0 ? intent.repoIds : (current?.repoIds ?? []);
      if (repoIds.length === 0) {
        return [text("Which repository is this about? Type @ to pick one.")];
      }
      const known = repoIds.filter((rid) => all.some((r) => r.repository_id === rid));
      if (known.length === 0) {
        return [text("That repository isn't connected anymore. Say \"list\" to see the ones that are.")];
      }

      const continuing = current !== null && sameSet(current.repoIds, known);
      let sent;
      try {
        sent = await sendChatMessage({
          conversationId: continuing ? current.id : null,
          repositoryIds: known,
          content: intent.question,
        });
      } catch (err) {
        if (err instanceof ApiError && err.status === 409) {
          return [text("I'm still answering your last question. Give it a moment.")];
        }
        throw err;
      }
      conversation.current = { id: sent.conversation_id, repoIds: known };

      dispatch({
        type: "settle",
        id,
        blocks: [{ type: "answer", text: "", citations: [], state: "waiting" }],
      });
      const close = openReplyStream(sent.stream_url, (frame) => {
        dispatch({ type: "frame", id, frame });
        if (frame.type === "done" || frame.type === "error") streams.current.delete(close);
      });
      streams.current.add(close);
      return null;
    },
    [],
  );

  const openConversation = useCallback(async (conversationId: string) => {
    try {
      const detail = await getConversation(conversationId);
      const repoIds = detail.repositories.map((r) => r.repository_id);
      conversation.current = { id: detail.id, repoIds };
      setContextRepoId(repoIds.length === 1 ? repoIds[0] : null);
      dispatch({
        type: "replace",
        turns: [
          { id: nextId(), role: "agent", busy: false, blocks: [text(`Back in “${detail.title}”. Ask a follow-up, or say “new chat” to start over.`)] },
          ...toTurns(detail),
        ],
      });
    } catch (err) {
      dispatch({ type: "push", turn: { id: nextId(), role: "agent", busy: false, blocks: [{ type: "error", error: describeError(err) }] } });
    }
  }, []);

  const respond = useCallback(
    async (id: string, intent: Intent, all: RepoSummary[]): Promise<Block[]> => {
      const byId = (ids: string[]) => all.filter((r) => ids.includes(r.repository_id));

      switch (intent.kind) {
        case "help":
          return [text(HELP)];
        case "say":
          return [text(intent.text)];
        case "install":
          return [
            text("Repositories are added on GitHub. Install the app on the ones you want and they'll show up here."),
            { type: "connect", target: "install" },
          ];
        case "refresh": {
          const fresh = await refresh();
          if (!fresh) return [text("Couldn't reach GitHub just now. Try again in a moment.")];
          const stale = fresh.filter((r) => r.current_index_status === "stale").map((r) => r.repository_id);
          return stale.length === 0
            ? [text(`Synced with GitHub. You have ${plural(fresh.length, "repository")}, and every index is current.`)]
            : [
                text(`Synced with GitHub. ${stale.length === 1 ? "1 index is" : `${stale.length} indexes are`} behind the latest commits. Say "re-index stale" to catch up.`),
                { type: "repos", repoIds: stale },
              ];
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
          return [];
        case "newChat":
          conversation.current = null;
          return [text("Fresh conversation. What do you want to know?")];
        case "openChat":
          await openConversation(intent.conversationId);
          return [];
        case "deleteChat": {
          const target = intent.conversationId;
          if (!target) {
            return [text("Which conversation? Say \"history\" to see them, then tell me which one to delete.")];
          }
          if (!intent.confirmed) {
            let title: string;
            try {
              title = (await getConversation(target)).title;
            } catch (err) {
              if (err instanceof ApiError && err.status === 404) return [text("That conversation is already gone.")];
              throw err;
            }
            return [{
              type: "confirm",
              prompt: `Delete “${title}”? This can't be undone.`,
              action: "Delete",
              then: { ...intent, confirmed: true },
              state: "pending",
            }];
          }
          try {
            await deleteConversation(target);
          } catch (err) {
            if (!(err instanceof ApiError && err.status === 404)) throw err;
          }
          if (conversation.current?.id !== target) return [text("Deleted.")];
          conversation.current = null;
          setContextRepoId(null);
          dispatch({ type: "keep", id });
          return [text("Deleted. Fresh conversation. What do you want to know?")];
        }
        case "history": {
          const items = await listConversations(15);
          return items.length === 0
            ? [text("No conversations yet. Mention a repository with @ and ask a question.")]
            : [text("Your recent conversations. Pick one to pick it back up:"), { type: "conversations", items }];
        }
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
              action: "Re-index",
              then: { ...intent, confirmed: true },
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
    [refresh, openConversation],
  );

  const run = useCallback(
    async (intent: Intent, existingId?: string) => {
      const id = existingId ?? nextId();
      if (!existingId) dispatch({ type: "push", turn: { id, role: "agent", blocks: [], busy: true } });

      const { repos, reposError } = latest.current;
      let blocks: Block[] | null;
      if (!repos) {
        blocks =
          reposError && describeError(reposError).kind === "auth"
            ? [text("You're signed out."), { type: "connect", target: "signin" }]
            : reposError
              ? [{ type: "error", error: describeError(reposError) }]
              : [text("Still loading your repositories. Try again in a moment.")];
      } else {
        try {
          blocks = intent.kind === "ask" ? await ask(id, intent, repos) : await respond(id, intent, repos);
        } catch (err) {
          blocks = [{ type: "error", error: describeError(err) }];
        }
      }
      if (blocks) dispatch({ type: "settle", id, blocks });
    },
    [respond, ask],
  );

  const submit = useCallback(
    (raw: string) => {
      const prompt = raw.trim();
      if (!prompt) return;
      dispatch({ type: "push", turn: { id: nextId(), role: "user", text: prompt, repoId: contextRepoId } });
      const id = nextId();
      dispatch({ type: "push", turn: { id, role: "agent", blocks: [], busy: true } });

      void (async () => {
        const openId = conversation.current?.id ?? null;
        const local = () => parseIntent(prompt, latest.current.repos ?? [], contextRepoId, openId);
        let intent = local();
        if (intent.kind !== "help") {
          try {
            intent = fromWire(
              await resolveIntent(
                { prompt, focusedRepositoryId: contextRepoId, conversationId: openId },
                ROUTER_DEADLINE_MS,
              ),
            );
          } catch {
            intent = local();
          }
        }
        const focus = "repoIds" in intent && intent.repoIds.length === 1 ? intent.repoIds[0] : null;
        if (focus) setContextRepoId(focus);
        await run(intent, id);
      })();
    },
    [contextRepoId, run],
  );

  const decide = useCallback(
    (turnId: string, index: number, then: Intent, accept: boolean) => {
      dispatch({ type: "decide", id: turnId, index, state: accept ? "accepted" : "declined" });
      if (accept) void run(then);
    },
    [run],
  );

  return { turns, submit, decide, openConversation, contextRepoId, setContextRepoId };
}

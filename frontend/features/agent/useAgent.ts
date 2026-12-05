"use client";

import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import {
  ApiError,
  deleteConversation,
  getConversation,
  isSignedOut,
  listConversations,
  logout,
  logoutAll,
  replyStreamUrl,
  resolveIntent,
  retryReply,
  sendChatMessage,
  setAutoReindex,
  startIndexing,
} from "@/lib/api-client";
import { followReply, isFinal, type FollowedReply } from "@/features/chat/stream";
import { branchFor, confirmReply, fromWire, matchesFilter, parseIntent } from "@/features/agent/intents";
import { SIGNED_OUT, autoReindexReport, failure, indexReport, plural, text } from "@/features/agent/replies";
import { nextId, pendingConfirm, reducer, toTurns } from "@/features/agent/thread";
import { withConversation } from "@/features/agent/url";
import type { Block, Intent } from "@/features/agent/types";
import type { ConversationDetail, RepoSummary } from "@/types/api";

const sameSet = (a: string[], b: string[]) => a.length === b.length && a.every((x) => b.includes(x));

const HELP =
  "Ask anything about your code: mention a repository with @ and I'll answer from its index, with links to the exact lines. I can also list your repositories and how current each index is, queue indexing or keep an index up to date by itself (\"keep @repo up to date\"), add repositories through GitHub, have a failed answer written again (\"try again\"), show your past conversations (\"history\"), reopen or delete one by what it was about, and start a fresh one (\"new chat\"). \"Sign out\" signs you out here, and \"sign out everywhere\" on every device.";

/** How long the backend router gets before the local parser answers instead. */
const ROUTER_DEADLINE_MS = 3500;

/** What acts on the repository list, and so has to wait for it. */
const NEEDS_REPOS: ReadonlySet<Intent["kind"]> = new Set(["list", "status", "index", "autoReindex", "ask"]);

export interface AgentDeps {
  repos: RepoSummary[] | null;
  reposError: Error | null;
  refresh: () => Promise<RepoSummary[] | null>;
  reload: () => Promise<RepoSummary[] | null>;
  /** A conversation to reopen on load: the one the URL names. */
  restoreConversationId?: string | null;
}

/** Owns the thread and turns each prompt into an intent, then into a reply. */
export function useAgent({ repos, reposError, refresh, reload, restoreConversationId = null }: AgentDeps) {
  const [turns, dispatch] = useReducer(reducer, []);
  const [contextRepoId, setContextRepoId] = useState<string | null>(null);
  const conversation = useRef<{ id: string; repoIds: string[] } | null>(null);
  /** The open conversation, mirrored into the URL so a reload reopens it. */
  const setConversation = useCallback((next: { id: string; repoIds: string[] } | null) => {
    conversation.current = next;
    const href = withConversation(window.location.href, next?.id ?? null);
    if (href !== `${window.location.pathname}${window.location.search}${window.location.hash}`) {
      window.history.replaceState(null, "", href);
    }
  }, []);
  // Prompts can be sent before the repo list arrives; the reply acts on
  // whatever has arrived by the time it is ready, not on what the closure saw.
  const latest = useRef({ repos, reposError, turns });
  useEffect(() => {
    latest.current = { repos, reposError, turns };
  }, [repos, reposError, turns]);
  const streams = useRef(new Set<() => void>());
  /** Stops following every answer; for when their turns leave the thread. */
  const closeStreams = useCallback(() => {
    streams.current.forEach((close) => close());
    streams.current.clear();
  }, []);

  useEffect(() => closeStreams, [closeStreams]);

  /** Follows an answer into turn `id` until it settles. */
  const follow = useCallback((id: string, reply: FollowedReply) => {
    const close = followReply(reply, (update) => {
      dispatch({ type: "frame", id, frame: update });
      if (update.type === "error" && update.code === "unauthorized") {
        dispatch({ type: "append", id, blocks: [{ type: "connect", target: "signin" }] });
      }
      if (isFinal(update)) streams.current.delete(close);
    });
    streams.current.add(close);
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
      setConversation({ id: sent.conversation_id, repoIds: known });

      dispatch({
        type: "settle",
        id,
        blocks: [{ type: "answer", text: "", citations: [], state: "waiting", replyId: sent.reply_id }],
      });
      follow(id, { url: sent.stream_url, conversationId: sent.conversation_id, replyId: sent.reply_id });
      return null;
    },
    [follow, setConversation],
  );

  /** Replaces the thread with a stored conversation. */
  const showConversation = useCallback(
    (detail: ConversationDetail) => {
      const repoIds = detail.repositories.map((r) => r.repository_id);
      setConversation({ id: detail.id, repoIds });
      setContextRepoId(repoIds.length === 1 ? repoIds[0] : null);
      closeStreams();
      const turns = toTurns(detail);
      dispatch({
        type: "replace",
        turns: [
          { id: nextId(), role: "agent", busy: false, blocks: [text(`Back in “${detail.title}”. Ask a follow-up, or say “new chat” to start over.`)] },
          ...turns,
        ],
      });
      for (const turn of turns) {
        const answer = turn.role === "agent" ? turn.blocks[0] : undefined;
        if (answer?.type === "answer" && answer.state === "waiting" && answer.replyId) {
          follow(turn.id, { url: replyStreamUrl(answer.replyId), conversationId: detail.id, replyId: answer.replyId });
        }
      }
    },
    [closeStreams, follow, setConversation],
  );

  /** Reads a stored conversation and shows it. Throws when it can't be read. */
  const loadConversation = useCallback(
    async (conversationId: string) => showConversation(await getConversation(conversationId)),
    [showConversation],
  );

  /** What a failed open says. A conversation that is gone leaves every history list too. */
  const openFailed = useCallback((conversationId: string, err: unknown): Block[] => {
    if (!(err instanceof ApiError && err.status === 404)) return failure(err);
    dispatch({ type: "forget", conversationId });
    return [text("That conversation is gone. Say \"history\" to see the ones you have.")];
  }, []);

  /** Has the failed last answer written again, streamed into this turn like a new one. */
  const retry = useCallback(
    async (id: string, intent: Extract<Intent, { kind: "retry" }>): Promise<Block[] | null> => {
      if (intent.conversationId === null) {
        return [text("There's no answer open to try again. Ask the question, or open the conversation first.")];
      }
      let retried;
      try {
        retried = await retryReply(intent.conversationId);
      } catch (err) {
        if (err instanceof ApiError && err.status === 409) {
          return [text("Only an answer that failed can be tried again, and only the last one. Ask a new question instead.")];
        }
        if (err instanceof ApiError && err.status === 404) return openFailed(intent.conversationId, err);
        throw err;
      }
      dispatch({
        type: "settle",
        id,
        blocks: [{ type: "answer", text: "", citations: [], state: "waiting", replyId: retried.reply_id }],
      });
      follow(id, { url: retried.stream_url, conversationId: intent.conversationId, replyId: retried.reply_id });
      return null;
    },
    [follow, openFailed],
  );

  /** A history row was picked: open it in a turn of its own, which waits while it loads. */
  const openConversation = useCallback(
    (conversationId: string) => {
      const id = nextId();
      dispatch({ type: "push", turn: { id, role: "agent", blocks: [], busy: true } });
      loadConversation(conversationId).catch((err: unknown) => {
        dispatch({ type: "settle", id, blocks: openFailed(conversationId, err) });
      });
    },
    [loadConversation, openFailed],
  );

  // A reload reopens the conversation it left, once. One that has gone since
  // says so and leaves the URL.
  const restored = useRef(false);
  useEffect(() => {
    // Only what the URL said on arrival: it names every conversation opened after.
    if (restored.current) return;
    restored.current = true;
    if (!restoreConversationId) return;
    const id = nextId();
    dispatch({ type: "push", turn: { id, role: "agent", blocks: [], busy: true } });
    getConversation(restoreConversationId).then(showConversation, (err: unknown) => {
      setConversation(null);
      dispatch({ type: "settle", id, blocks: openFailed(restoreConversationId, err) });
    });
  }, [restoreConversationId, showConversation, openFailed, setConversation]);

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
        case "retry":
          return [];
        case "signOut": {
          if (intent.everywhere && !intent.confirmed) {
            return [{
              type: "confirm",
              prompt: "Sign out on every device, this one included? Each will need to sign in with GitHub again.",
              action: "Sign out everywhere",
              then: { ...intent, confirmed: true },
              state: "pending",
            }];
          }
          await (intent.everywhere ? logoutAll() : logout());
          closeStreams();
          // A full navigation: every cached state on this page is about a signed-out visitor now.
          window.location.href = "/";
          return [text(intent.everywhere ? "Signed out everywhere." : "Signed out.")];
        }
        case "newChat":
          setConversation(null);
          return [text("Fresh conversation. What do you want to know?")];
        case "openChat":
          try {
            // On success the thread is replaced, this turn with it.
            await loadConversation(intent.conversationId);
            return [];
          } catch (err) {
            return openFailed(intent.conversationId, err);
          }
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
              if (!(err instanceof ApiError && err.status === 404)) throw err;
              dispatch({ type: "forget", conversationId: target });
              return [text("That conversation is already gone.")];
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
          dispatch({ type: "forget", conversationId: target });
          if (conversation.current?.id !== target) return [text("Deleted.")];
          setConversation(null);
          setContextRepoId(null);
          closeStreams();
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
          // Switching branches replaces an index, so it is confirmed like a rebuild.
          const switches = intent.branch !== null && targets.some((r) => r.last_indexed_commit_sha !== null);
          if (!intent.confirmed && (targets.length > 1 || rebuilds || switches)) {
            const what = targets.length > 1 ? plural(targets.length, "repository") : targets[0].full_name;
            const of = intent.branch === null ? what : `the ${intent.branch} branch of ${what}`;
            return [{
              type: "confirm",
              prompt: switches
                ? `Index ${of}? It replaces the current index; code the branches share keeps its embeddings.`
                : rebuilds
                  ? `Re-index ${of}? Unchanged code keeps its embeddings; only what changed uses API quota.`
                  : `Index ${of}? This embeds the code and uses API quota.`,
              action: rebuilds && !switches ? "Re-index" : "Index",
              then: { ...intent, confirmed: true },
              state: "pending",
            }];
          }
          const results = await Promise.allSettled(
            targets.map((r) => startIndexing(r.repository_id, branchFor(r, intent.branch))),
          );
          // The new jobs are Axum's own news: no need to ask GitHub.
          void reload();
          return indexReport(targets, results);
        }
        case "autoReindex": {
          const targets = byId(intent.repoIds);
          if (targets.length === 0) {
            return [text("Which repository should keep itself up to date? Mention it with @.")];
          }
          // Reversible and cheap with reused embeddings, so no confirmation.
          const results = await Promise.allSettled(
            targets.map((r) => setAutoReindex(r.repository_id, intent.enabled)),
          );
          void reload();
          return autoReindexReport(targets, intent.enabled, results);
        }
      }
    },
    [refresh, reload, loadConversation, openFailed, closeStreams, setConversation],
  );

  const run = useCallback(
    async (intent: Intent, existingId?: string) => {
      const id = existingId ?? nextId();
      if (!existingId) dispatch({ type: "push", turn: { id, role: "agent", blocks: [], busy: true } });

      const { repos, reposError } = latest.current;
      let blocks: Block[] | null;
      if (!repos && NEEDS_REPOS.has(intent.kind)) {
        if (!reposError) blocks = [text("Still loading your repositories. Try again in a moment.")];
        else if (isSignedOut(reposError)) blocks = SIGNED_OUT;
        else blocks = [...failure(reposError), text("I'll keep trying. Say \"refresh\" to try again now.")];
      } else {
        try {
          const all = repos ?? [];
          blocks =
            intent.kind === "ask"
              ? await ask(id, intent, all)
              : intent.kind === "retry"
                ? await retry(id, intent)
                : await respond(id, intent, all);
        } catch (err) {
          blocks = failure(err);
        }
      }
      if (blocks) dispatch({ type: "settle", id, blocks });
    },
    [respond, ask, retry],
  );

  const decide = useCallback(
    (turnId: string, index: number, then: Intent, accept: boolean) => {
      dispatch({ type: "decide", id: turnId, index, state: accept ? "accepted" : "declined" });
      if (accept) void run(then);
    },
    [run],
  );

  const submit = useCallback(
    (raw: string) => {
      const prompt = raw.trim();
      if (!prompt) return;
      dispatch({ type: "push", turn: { id: nextId(), role: "user", text: prompt, repoId: contextRepoId } });

      // "yes" or "no" while the last reply is asking answers that question.
      const pending = pendingConfirm(latest.current.turns);
      const reply = pending && confirmReply(prompt);
      if (pending && reply) {
        decide(pending.turnId, pending.index, pending.then, reply === "yes");
        if (reply === "no") {
          dispatch({ type: "push", turn: { id: nextId(), role: "agent", blocks: [text("Okay, I've left it as it was.")], busy: false } });
        }
        return;
      }

      const id = nextId();
      dispatch({ type: "push", turn: { id, role: "agent", blocks: [], busy: true } });

      // Whatever goes wrong, the turn settles: a turn left busy reads as
      // "thinking" forever.
      void (async () => {
        try {
          const openId = conversation.current?.id ?? null;
          const local = () => parseIntent(prompt, latest.current.repos ?? [], contextRepoId, openId);
          let intent = local();
          if (intent.kind !== "help") {
            const routed = await resolveIntent(
              { prompt, focusedRepositoryId: contextRepoId, conversationId: openId },
              ROUTER_DEADLINE_MS,
            ).then(fromWire, () => null);
            intent = routed ?? local();
          }
          const focus = "repoIds" in intent && intent.repoIds.length === 1 ? intent.repoIds[0] : null;
          if (focus) setContextRepoId(focus);
          await run(intent, id);
        } catch (err) {
          dispatch({ type: "settle", id, blocks: failure(err) });
        }
      })();
    },
    [contextRepoId, run, decide],
  );

  return { turns, submit, decide, openConversation, contextRepoId, setContextRepoId };
}

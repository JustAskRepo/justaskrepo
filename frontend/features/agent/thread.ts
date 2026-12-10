import type { ReplyUpdate } from "@/features/chat/stream";
import type { Block, Intent, Turn } from "@/features/agent/types";
import type { ConversationDetail } from "@/types/api";

/**
 * What each event does to the thread, kept free of React so it can be tested
 * on its own. `useAgent` decides when the events happen.
 */

export type Action =
  | { type: "push"; turn: Turn }
  | { type: "replace"; turns: Turn[] }
  | { type: "keep"; id: string }
  | { type: "frame"; id: string; frame: ReplyUpdate }
  | { type: "settle"; id: string; blocks: Block[] }
  | { type: "append"; id: string; blocks: Block[] }
  /** Drops a conversation that no longer exists from every history list. */
  | { type: "forget"; conversationId: string }
  | { type: "decide"; id: string; index: number; state: "accepted" | "declined" };

/** Unique across hot reloads and reopened conversations, unlike a counter. */
export const nextId = () => crypto.randomUUID();

export function reducer(turns: Turn[], action: Action): Turn[] {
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
    case "append":
      return turns.map((t) =>
        t.id === action.id && t.role === "agent" ? { ...t, blocks: [...t.blocks, ...action.blocks] } : t,
      );
    case "forget":
      return turns.map((t) =>
        t.role === "agent" && t.blocks.some((b) => b.type === "conversations")
          ? {
              ...t,
              blocks: t.blocks.map((b) =>
                b.type === "conversations"
                  ? { ...b, items: b.items.filter((c) => c.id !== action.conversationId) }
                  : b,
              ),
            }
          : t,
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

/**
 * The confirmation a typed "yes" or "no" answers: one still pending in the
 * latest agent turn. Once anything newer has been said, an old question is
 * answered only by its buttons.
 */
export function pendingConfirm(turns: readonly Turn[]): { turnId: string; index: number; then: Intent } | null {
  const last = turns.findLast((t) => t.role === "agent");
  if (!last || last.role !== "agent") return null;
  const index = last.blocks.findLastIndex((b) => b.type === "confirm" && b.state === "pending");
  const block = last.blocks[index];
  return block?.type === "confirm" ? { turnId: last.id, index, then: block.then } : null;
}

type AnswerBlock = Extract<Block, { type: "answer" }>;

export const ELSEWHERE = "Still being written. It will appear here when it's done.";

/** Folds one update into the answer it belongs to. */
export function applyFrame(answer: AnswerBlock, update: ReplyUpdate): AnswerBlock {
  switch (update.type) {
    // Sent once, before any token. A generation that took over an abandoned
    // answer sends it again, and starts the text over.
    case "sources":
      return { ...answer, citations: update.citations, text: "", state: "waiting", note: undefined };
    case "token":
      return { ...answer, state: "streaming", text: answer.text + update.delta, note: undefined };
    case "done":
      return { ...answer, state: "done", note: undefined };
    case "error":
      return { ...answer, state: "failed", error: update.message, note: undefined };
    case "elsewhere":
      return { ...answer, note: ELSEWHERE };
    case "settled":
      return {
        ...answer,
        text: update.text,
        citations: update.citations,
        state: update.failed ? "failed" : "done",
        error: update.error ?? undefined,
        note: undefined,
      };
  }
}

/**
 * A stored conversation as thread turns, so it reads like it was just asked.
 * An unfinished answer waits with a note; the caller follows it to the end.
 */
export function toTurns(conversation: ConversationDetail): Turn[] {
  const single = conversation.repositories.length === 1 ? conversation.repositories[0].repository_id : null;
  return conversation.messages.map((m): Turn => {
    if (m.role === "user") return { id: nextId(), role: "user", text: m.content, repoId: single };
    const settled = m.status === "complete" || m.status === "failed";
    return {
      id: nextId(),
      role: "agent",
      busy: false,
      blocks: [
        {
          type: "answer",
          text: m.content,
          citations: m.citations,
          state: m.status === "complete" ? "done" : m.status === "failed" ? "failed" : "waiting",
          error: m.error ?? undefined,
          note: settled ? undefined : ELSEWHERE,
          replyId: m.id,
        },
      ],
    };
  });
}

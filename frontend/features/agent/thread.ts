import type { Block, Turn } from "@/features/agent/types";
import type { ChatFrame, ConversationDetail } from "@/types/api";

/**
 * What each event does to the thread, kept free of React so it can be tested
 * on its own. `useAgent` decides when the events happen.
 */

export type Action =
  | { type: "push"; turn: Turn }
  | { type: "replace"; turns: Turn[] }
  | { type: "keep"; id: string }
  | { type: "frame"; id: string; frame: ChatFrame }
  | { type: "settle"; id: string; blocks: Block[] }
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
export function applyFrame(answer: AnswerBlock, frame: ChatFrame): AnswerBlock {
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
export function toTurns(conversation: ConversationDetail): Turn[] {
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

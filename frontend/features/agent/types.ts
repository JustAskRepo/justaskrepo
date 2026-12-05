import type { ChatCitation, ConversationSummary, IndexStatus, InstallProblem } from "@/types/api";
import type { FriendlyError } from "@/lib/errors";

export type RepoFilter = IndexStatus | "attention" | "all";

/**
 * What the user asked for, resolved against their repositories. The backend
 * router produces it (`POST /api/chat/intents`, ADR-012); `parseIntent` is the
 * local fallback when the router is slow or unreachable.
 */
export type Intent =
  | { kind: "list"; filter: RepoFilter }
  | { kind: "status"; repoIds: string[] }
  /** `branch`: a name, `"default"`, or `null` to re-index the branch each index already follows. */
  | { kind: "index"; repoIds: string[]; branch: string | null; confirmed: boolean }
  /** Whether these indexes re-index themselves when their branch moves. */
  | { kind: "autoReindex"; repoIds: string[]; enabled: boolean }
  /** `repository`: `owner/name` the user named; `problem`: why GitHub won't install the App there. */
  | { kind: "install"; repository: string | null; problem: InstallProblem | null }
  | { kind: "refresh" }
  | { kind: "ask"; repoIds: string[]; question: string }
  | { kind: "newChat" }
  | { kind: "history" }
  | { kind: "openChat"; conversationId: string }
  /** `null` when no conversation was named and none is open. */
  | { kind: "deleteChat"; conversationId: string | null; confirmed: boolean }
  /** Write the conversation's failed last answer again; `null` when none is open. */
  | { kind: "retry"; conversationId: string | null }
  /** `everywhere` ends every session, this one included, and is confirmed first. */
  | { kind: "signOut"; everywhere: boolean; confirmed: boolean }
  | { kind: "say"; text: string }
  | { kind: "help" };

/**
 * Agent replies are made of blocks. Repo-bearing blocks hold ids, not
 * snapshots, so they render from the live, polled repo list and keep updating
 * after the turn that produced them.
 */
export type Block =
  | { type: "text"; text: string }
  | { type: "repos"; repoIds: string[] }
  | { type: "progress"; repoIds: string[] }
  /** `then` runs if the user accepts; `action` labels that button. */
  | { type: "confirm"; prompt: string; action: string; then: Intent; state: "pending" | "accepted" | "declined" }
  /** `repository` opens GitHub's install page with that repository already chosen. */
  | { type: "connect"; target: "signin" | "install"; repository?: string }
  | { type: "error"; error: FriendlyError }
  /** `note` says why an unsettled answer is not streaming; `replyId` is the stored answer. */
  | {
      type: "answer";
      text: string;
      citations: ChatCitation[];
      state: AnswerState;
      error?: string;
      note?: string;
      replyId?: string;
    }
  | { type: "conversations"; items: ConversationSummary[] };

/** `waiting` until the first token, `streaming` while text arrives. */
export type AnswerState = "waiting" | "streaming" | "done" | "failed";

export type Turn =
  | { id: string; role: "user"; text: string; repoId: string | null }
  | { id: string; role: "agent"; blocks: Block[]; busy: boolean };

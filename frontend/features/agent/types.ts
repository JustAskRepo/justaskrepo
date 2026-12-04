import type { IndexStatus } from "@/types/api";
import type { FriendlyError } from "@/lib/errors";

export type RepoFilter = IndexStatus | "attention" | "all";

/**
 * What the user asked for, resolved against their repositories. This is the
 * seam the backend `assistant` module replaces: today `parseIntent` produces it
 * locally; later a tool call does, and nothing below this type changes.
 */
export type Intent =
  | { kind: "list"; filter: RepoFilter }
  | { kind: "status"; repoIds: string[] }
  | { kind: "index"; repoIds: string[]; confirmed: boolean }
  | { kind: "install" }
  | { kind: "refresh" }
  | { kind: "ask"; repoId: string | null; question: string }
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
  | { type: "confirm"; prompt: string; repoIds: string[]; state: "pending" | "accepted" | "declined" }
  | { type: "connect"; target: "signin" | "install" }
  | { type: "error"; error: FriendlyError }
  | { type: "unanswered"; repoId: string; question: string };

export type Turn =
  | { id: string; role: "user"; text: string; repoId: string | null }
  | { id: string; role: "agent"; blocks: Block[]; busy: boolean };

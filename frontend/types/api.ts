/**
 * Shared DTO types mirroring the Axum backend API (see
 * extras/JustAskRepo-Architecture.md §6 data model and §9 API design).
 *
 * These are the wire shapes the browser exchanges directly with the Rust/Axum
 * backend over `/api/*` (this is a static export — there is no BFF layer).
 * Keep them in sync with the backend's response types.
 */

export type IndexStatus =
  | "never_indexed"
  | "queued"
  | "indexing"
  | "indexed"
  | "failed"
  | "stale";

export type JobStatus =
  | "queued"
  | "running"
  | "succeeded"
  | "failed"
  | "cancelled";

export type JobStage = "cloning" | "chunking" | "embedding" | "storing";

/** A single repository as listed on the dashboard (GET /repositories). */
export interface RepoSummary {
  repository_id: string;
  owner_login: string;
  name: string;
  full_name: string;
  is_private: boolean;
  default_branch: string;
  current_index_status: IndexStatus;
  last_indexed_commit_sha: string | null;
  /** Where the indexed branch was last seen; differs from the indexed commit when stale. */
  head_commit_sha: string | null;
  last_indexed_at: string | null;
  /** Re-indexes itself when its branch moves; only ever true with an index. */
  auto_reindex: boolean;
  /** The branch the index follows; `null` for the default branch, or no index. */
  indexed_branch: string | null;
}

/** Summary of an index job, embedded in repo status responses. */
export interface IndexJob {
  id: string;
  status: JobStatus;
  current_stage: JobStage | null;
  /** Live progress percentage sourced from Valkey (0–100). */
  pct?: number;
  /** Chunks stored, and how many kept their vector from the index replaced; set once it succeeds. */
  chunk_count: number | null;
  reused_count: number | null;
  /** The branch the job indexes; `null` for the default branch. */
  branch: string | null;
}

/** GET /repositories/:id/status. */
export interface RepoStatus {
  repository_id: string;
  current_index_status: IndexStatus;
  last_indexed_commit_sha: string | null;
  /** Where the indexed branch was last seen; differs from the indexed commit when stale. */
  head_commit_sha: string | null;
  last_indexed_at: string | null;
  /** Re-indexes itself when its branch moves. */
  auto_reindex: boolean;
  /** The branch the index follows; `null` for the default branch, or no index. */
  indexed_branch: string | null;
  last_index_job: IndexJob | null;
}

/** 202 response from POST /repositories/:id/index. */
export interface EnqueueIndexResponse {
  job_id: string;
  status: JobStatus;
  repository_id: string;
  deduped: boolean;
  /** The branch the job indexes, `null` for the default; a deduped job's may differ from the one asked for. */
  branch: string | null;
}

/** 202 response from POST /chat/conversations/:id/retry. */
export interface RetriedReply {
  reply_id: string;
  stream_url: string;
}

/** A source an answer may cite as `[number]`, pinned to the commit it was read at. */
export interface ChatCitation {
  number: number;
  repository: string;
  commit_sha: string;
  path: string;
  start_line: number;
  end_line: number;
}

/** 202 response from POST /chat/messages. The answer is read from `stream_url`. */
export interface SentMessage {
  conversation_id: string;
  message_id: string;
  reply_id: string;
  stream_url: string;
}

/**
 * One SSE message on the reply stream, in order: `sources` once, `token`s as
 * the answer is written, then exactly one `done` or `error`.
 */
export type ChatFrame =
  | { type: "sources"; citations: ChatCitation[] }
  | { type: "token"; delta: string }
  | { type: "done"; message_id: string }
  | { type: "error"; code: string; message: string };

export type MessageStatus = "pending" | "streaming" | "complete" | "failed";

export interface ChatMessage {
  id: string;
  role: "user" | "assistant";
  content: string;
  status: MessageStatus;
  citations: ChatCitation[];
  error: string | null;
  created_at: string;
}

/** Why the App can't be installed on a repository the user named. */
export type InstallProblem =
  | { code: "not_a_repository" }
  | { code: "account_not_found" }
  /** The App is private, so GitHub installs it only on `app_owner`'s account. */
  | { code: "app_private"; app_owner: string };

/** POST /chat/intents — what a prompt asks for, as chosen by the backend router. */
export type WireIntent =
  | { kind: "list"; filter: "all" | "indexed" | "never_indexed" | "stale" | "failed" | "indexing" | "attention" }
  | { kind: "status"; repository_ids: string[] }
  /** `branch`: one the user named, `"default"` for the default branch, or absent to keep each index's own. */
  | { kind: "index"; repository_ids: string[]; branch?: string | null }
  | { kind: "set_auto_reindex"; repository_ids: string[]; enabled: boolean }
  /** `repository`: `owner/name` when the prompt named one; `problem`: why GitHub won't install the App there. */
  | { kind: "install"; repository?: string | null; problem?: InstallProblem | null }
  | { kind: "refresh" }
  | { kind: "ask"; repository_ids: string[]; question: string }
  | { kind: "new_chat" }
  | { kind: "history" }
  | { kind: "open_conversation"; conversation_id: string }
  | { kind: "delete_conversation"; conversation_id: string | null }
  | { kind: "retry_answer"; conversation_id: string }
  | { kind: "sign_out"; everywhere: boolean }
  | { kind: "reply"; text: string };

/** GET /chat/conversations row. */
export interface ConversationSummary {
  id: string;
  title: string;
  repositories: string[];
  updated_at: string;
}

/** GET /chat/conversations/:id. */
export interface ConversationDetail {
  id: string;
  title: string;
  repositories: { repository_id: string; full_name: string }[];
  messages: ChatMessage[];
  updated_at: string;
}

/**
 * GET /api/me — who the current session belongs to.
 *
 * The ids come from the session record; the profile is read from `users` on
 * every call, so a GitHub rename shows up on the next request rather than
 * whenever the 30-day session finally expires.
 *
 * `name` and `avatar_url` are nullable rather than optional — the backend
 * always sends the keys, GitHub just does not always have values for them. The
 * fallbacks in `features/session/identity.ts` exist for that, not for a missing
 * field. `email` is stored but deliberately not sent: nothing renders it.
 */
export interface Me {
  user_id: number;
  github_id: number;
  username: string;
  name: string | null;
  avatar_url: string | null;
}

import type {
  ConversationDetail,
  ConversationSummary,
  EnqueueIndexResponse,
  Me,
  RetriedReply,
  RepoStatus,
  RepoSummary,
  SentMessage,
  WireIntent,
} from "@/types/api";

/**
 * Typed browser fetch wrapper. This is a **static export** — there is no Next
 * server and no BFF. The browser calls the Axum backend directly, same-origin,
 * under `/api/*` (Axum serves the exported UI at `/` and mounts its API under
 * `/api`). Same-origin means relative paths and the session cookie is sent
 * automatically — no build-time API URL, no token handling in the client.
 *
 * Auth is a same-origin httpOnly session cookie set by Axum's GitHub OAuth flow
 * (see `githubLoginUrl`). The browser never sees or holds a token.
 */

/** Axum API prefix, same origin as the static assets. */
const API_BASE = "/api";

/**
 * A non-2xx response from Axum: the status, and the `{ code, message }` body
 * every Axum error carries (`code` is stable, `message` is for people), plus
 * `Retry-After` on a 429.
 */
export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly path: string,
    readonly body: { code: string; message: string } | null = null,
    readonly retryAfterSecs: number | null = null,
  ) {
    super(`API ${path} failed: ${status}${body ? ` (${body.code}: ${body.message})` : ""}`);
    this.name = "ApiError";
  }

  /**
   * No session, or an expired one: the visitor needs to sign in again. Not a
   * 403, which is the Origin check refusing a write while the session is fine.
   */
  get isUnauthorized(): boolean {
    return this.status === 401;
  }
}

/** The visitor has no session: retrying won't help, signing in will. */
export const isSignedOut = (err: unknown) => err instanceof ApiError && err.isUnauthorized;

/** The `ApiError` for a non-2xx response, with the server's body when it sent one. */
export async function apiError(res: Response, path: string): Promise<ApiError> {
  let body: { code: string; message: string } | null = null;
  try {
    const parsed: unknown = await res.json();
    if (
      typeof parsed === "object" &&
      parsed !== null &&
      "code" in parsed &&
      "message" in parsed &&
      typeof parsed.code === "string" &&
      typeof parsed.message === "string"
    ) {
      body = { code: parsed.code, message: parsed.message };
    }
  } catch {
    // Not JSON: a proxy's error page, or no body at all.
  }
  const retryAfter = Number(res.headers.get("Retry-After"));
  return new ApiError(res.status, path, body, Number.isFinite(retryAfter) && retryAfter > 0 ? retryAfter : null);
}

/**
 * The request never got a response at all — offline, DNS failure, connection
 * refused, CORS. Distinct from `ApiError`, which means the server answered and
 * said no.
 */
export class NetworkError extends Error {
  constructor(
    readonly path: string,
    options?: { cause?: unknown },
  ) {
    super(`Network request to ${path} failed`, options);
    this.name = "NetworkError";
  }
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  let res: Response;
  try {
    res = await fetch(`${API_BASE}${path}`, {
      ...init,
      // Send the Axum session cookie on every call (explicit; same-origin anyway).
      credentials: "include",
      headers: { "Content-Type": "application/json", ...init?.headers },
    });
  } catch (cause) {
    // fetch only rejects when the request never completed — a real "offline",
    // not a 4xx/5xx. Naming it here keeps that distinction all the way to the UI.
    throw new NetworkError(path, { cause });
  }
  if (!res.ok) {
    throw await apiError(res, path);
  }
  return res.json() as Promise<T>;
}

/**
 * GET /api/repositories.
 *
 * Pass `{ refresh: true }` for a deliberate refresh — a button press, not a
 * poll. Axum re-reads the App installation from GitHub before answering, which
 * it otherwise throttles so a polling tab does not become a polling client of
 * GitHub. Only use it where a person asked.
 */
export function getRepos(options: { refresh?: boolean } = {}): Promise<RepoSummary[]> {
  return request<RepoSummary[]>(options.refresh ? "/repositories?refresh=1" : "/repositories");
}

/** GET /api/repositories/:id/status. */
export function getRepoStatus(repoId: string): Promise<RepoStatus> {
  return request<RepoStatus>(`/repositories/${repoId}/status`);
}

/**
 * POST /api/repositories/:id/index. With no `branch` it re-indexes the branch
 * the index already follows; naming one switches the index to it, and an
 * unknown branch is refused with a `422` saying so.
 */
export function startIndexing(repoId: string, branch?: string): Promise<EnqueueIndexResponse> {
  return request<EnqueueIndexResponse>(`/repositories/${repoId}/index`, {
    method: "POST",
    ...(branch === undefined ? {} : { body: JSON.stringify({ branch }) }),
  });
}

/** PUT /api/repositories/:id/auto-reindex — 409 when the repository has never been indexed. */
export function setAutoReindex(repoId: string, enabled: boolean): Promise<void> {
  return requestNoContent(`/repositories/${repoId}/auto-reindex`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ enabled }),
  });
}

/**
 * POST /api/chat/messages — store a question and get the reply to stream.
 *
 * Starts a conversation over `repositoryIds` when `conversationId` is null;
 * an existing conversation keeps the repositories it started with. The answer
 * is read from `stream_url` by `followReply` (`features/chat/stream.ts`), a
 * fetch that carries the session cookie like any same-origin request — no
 * ticket (ADR-008 §7). `409` means the previous answer is still being written.
 */
export function sendChatMessage(input: {
  conversationId: string | null;
  repositoryIds: string[];
  content: string;
}): Promise<SentMessage> {
  return request<SentMessage>("/chat/messages", {
    method: "POST",
    body: JSON.stringify({
      conversation_id: input.conversationId,
      repository_ids: input.repositoryIds,
      content: input.content,
    }),
  });
}

/**
 * POST /api/chat/intents — ask the backend router what a prompt wants.
 *
 * Rejects after `deadlineMs` so a slow model never stalls the prompt box; the
 * caller falls back to local parsing.
 */
export async function resolveIntent(
  input: { prompt: string; focusedRepositoryId: string | null; conversationId: string | null },
  deadlineMs: number,
): Promise<WireIntent> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), deadlineMs);
  try {
    return await request<WireIntent>("/chat/intents", {
      method: "POST",
      signal: controller.signal,
      body: JSON.stringify({
        prompt: input.prompt,
        focused_repository_id: input.focusedRepositoryId,
        conversation_id: input.conversationId,
      }),
    });
  } finally {
    clearTimeout(timer);
  }
}

/**
 * POST /api/chat/conversations/:id/retry — set the failed last answer up to be
 * written again, then stream it from `stream_url` like a new one. `409` when
 * the last answer hasn't failed.
 */
export function retryReply(conversationId: string): Promise<RetriedReply> {
  return request<RetriedReply>(`/chat/conversations/${encodeURIComponent(conversationId)}/retry`, { method: "POST" });
}

/** GET /api/chat/conversations — most recently active first. */
export function listConversations(limit = 20): Promise<ConversationSummary[]> {
  return request<ConversationSummary[]>(`/chat/conversations?limit=${limit}`);
}

/** GET /api/chat/conversations/:id. */
export function getConversation(id: string, signal?: AbortSignal): Promise<ConversationDetail> {
  return request<ConversationDetail>(`/chat/conversations/${encodeURIComponent(id)}`, { signal });
}

/** GET /api/chat/messages/:id/stream — where an answer is read from; `SentMessage.stream_url` for a new one. */
export function replyStreamUrl(replyId: string): string {
  return `${API_BASE}/chat/messages/${encodeURIComponent(replyId)}/stream`;
}

/** DELETE /api/chat/conversations/:id — answers `204`. */
export function deleteConversation(id: string): Promise<void> {
  return requestNoContent(`/chat/conversations/${encodeURIComponent(id)}`, { method: "DELETE" });
}

/**
 * URL that kicks off GitHub OAuth on the backend. Navigate the browser here
 * (a full navigation, not fetch) — Axum runs the OAuth dance, sets the session
 * cookie, and redirects back to the app.
 */
export function githubLoginUrl(): string {
  return `${API_BASE}/auth/github`;
}

/**
 * URL that starts GitHub App installation. Navigate the browser here (a full
 * navigation, not fetch) — Axum redirects on to GitHub's installation screen
 * and handles the return trip.
 *
 * The install target is a GitHub URL built from the App's slug, which is
 * backend config (see `INSTALL_URL`, ARCHITECTURE.md §5.1). A static export has
 * no env vars, so the frontend must not try to construct it: it asks Axum,
 * exactly as sign-in does.
 */
export function githubAppInstallUrl(repository?: string): string {
  const base = `${API_BASE}/installations/new`;
  return repository ? `${base}?${new URLSearchParams({ repository })}` : base;
}

/** GET /api/me — identity behind the session cookie. 401 when signed out. */
export function getMe(): Promise<Me> {
  return request<Me>("/me");
}

/**
 * For routes that answer `204` with no body. `request` cannot serve them — it
 * always parses the response as JSON, and there is nothing to parse.
 */
async function requestNoContent(path: string, init?: RequestInit): Promise<void> {
  let res: Response;
  try {
    res = await fetch(`${API_BASE}${path}`, { ...init, credentials: "include" });
  } catch (cause) {
    throw new NetworkError(path, { cause });
  }
  if (!res.ok) {
    throw await apiError(res, path);
  }
}

/**
 * POST /api/auth/logout — revoke the current session.
 *
 * A fetch, not a navigation. AUTHENTICATION.md §Logout Flow specifies a POST,
 * and mutating routes carry an Origin check, so a full-page GET would be
 * rejected rather than sign anyone out. Axum answers `204` and returns a
 * `Max-Age=0` cookie that clears the session cookie; callers navigate on their
 * own once this resolves.
 *
 * A `401` resolves instead of throwing. The route sits behind the session
 * middleware, so an already-expired session never reaches it — and "there is no
 * session to revoke" is precisely the state the caller asked for. Surfacing it
 * as an error would fail the sign-out that needed no work, which is the one the
 * user is least able to act on.
 *
 * `403` is deliberately *not* folded in: it is the Origin check rejecting the
 * request as forged. Nothing was revoked, the session is still live, and
 * reporting success would be a lie.
 */
export async function logout(): Promise<void> {
  try {
    await requestNoContent("/auth/logout", { method: "POST" });
  } catch (err) {
    if (err instanceof ApiError && err.status === 401) return;
    throw err;
  }
}

/**
 * POST /api/auth/logout/all — revoke every session for this user, this device
 * included. Same `204` and same cookie clearing as `logout`.
 *
 * No 401 exemption here, and the asymmetry is the point: a 401 means the route
 * never ran, so this user's *other* sessions are still alive. Resolving would
 * report "signed out everywhere" for a device that is still signed in.
 */
export function logoutAll(): Promise<void> {
  return requestNoContent("/auth/logout/all", { method: "POST" });
}

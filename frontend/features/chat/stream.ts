import { createSseParser } from "@/features/chat/sse";
import { ApiError, getConversation } from "@/lib/api-client";
import { backoffDelay } from "@/lib/backoff";
import { describeError } from "@/lib/errors";
import type { ChatCitation, ChatFrame, ConversationDetail } from "@/types/api";

/**
 * What the thread hears about one answer: the wire frames, and two the client
 * adds when it cannot stream.
 */
export type ReplyUpdate =
  | ChatFrame
  /** Being written where this tab can't stream it; read back once it settles. */
  | { type: "elsewhere" }
  /** The settled answer, read back from the conversation. Replaces anything streamed. */
  | { type: "settled"; text: string; citations: ChatCitation[]; failed: boolean; error: string | null };

export const isFinal = (update: ReplyUpdate) =>
  update.type === "done" || update.type === "error" || update.type === "settled";

export interface FollowedReply {
  url: string;
  conversationId: string;
  replyId: string;
}

export interface Timing {
  /** Silence this long means the connection is dead; the server sends a keep-alive every 15 s. */
  idleMs: number;
  /** How often the conversation is read back while the answer is written elsewhere. */
  pollMs: number;
  /**
   * How long an answer may stay unsettled before its writer is presumed gone
   * and the stream is asked for again, which takes the answer over. Just past
   * the server's three-minute `STALE_REPLY_SECS`.
   */
  staleMs: number;
  /** Failed read-backs in a row before giving up. */
  maxFailures: number;
}

const TIMING: Timing = { idleMs: 45_000, pollMs: 2_000, staleMs: 190_000, maxFailures: 5 };

const SIGNED_OUT: ChatFrame = {
  type: "error",
  code: "unauthorized",
  message: "You're signed out, so this answer can't be shown. Sign in, then reopen the conversation.",
};
const GONE: ChatFrame = {
  type: "error",
  code: "not_found",
  message: "That answer is gone. Its conversation may have been deleted.",
};
const LOST: ChatFrame = {
  type: "error",
  code: "connection",
  message: "Lost the connection while answering. Say \"history\" in a moment to read the finished answer.",
};

/**
 * Follows one answer until it settles. The answer is written server-side
 * whether or not anyone reads it (ADR-011 §2), so a stream that is refused
 * (`409`: another request is writing it) or drops is not the end of it: the
 * conversation is read back until the answer settles. Never reconnects into
 * the `409` window the way `EventSource` would.
 *
 * Returns a function that stops following.
 */
export function followReply(
  reply: FollowedReply,
  onUpdate: (update: ReplyUpdate) => void,
  timing: Timing = TIMING,
): () => void {
  const stop = new AbortController();
  let finished = false;
  const emit = (update: ReplyUpdate) => {
    if (finished) return;
    if (isFinal(update)) {
      finished = true;
      stop.abort();
    }
    onUpdate(update);
  };

  const follow = async () => {
    for (;;) {
      const opened = await openOnce(reply.url, stop.signal, timing.idleMs, emit);
      if (finished) return;
      if (opened.kind === "refused" && opened.status !== 409) {
        if (opened.status === 401) return emit(SIGNED_OUT);
        if (opened.status === 404) return emit(GONE);
        const error = describeError(new ApiError(opened.status, reply.url));
        return emit({ type: "error", code: `http_${opened.status}`, message: error.body });
      }
      emit({ type: "elsewhere" });
      const settled = await readBack(reply, stop.signal, timing);
      if (settled) return emit(settled);
    }
  };
  follow().catch(() => {
    if (!stop.signal.aborted) emit(LOST);
  });

  return () => {
    finished = true;
    stop.abort();
  };
}

type Opened = { kind: "ended" } | { kind: "refused"; status: number } | { kind: "dropped" };

/** One stream request. Frames go to `emit`; the result says how it stopped. */
async function openOnce(
  url: string,
  stop: AbortSignal,
  idleMs: number,
  emit: (update: ReplyUpdate) => void,
): Promise<Opened> {
  const attempt = new AbortController();
  const abort = () => attempt.abort();
  stop.addEventListener("abort", abort, { once: true });
  let idle: ReturnType<typeof setTimeout> | undefined;
  const touch = () => {
    clearTimeout(idle);
    idle = setTimeout(abort, idleMs);
  };

  try {
    touch();
    const res = await fetch(url, {
      credentials: "include",
      cache: "no-store",
      headers: { Accept: "text/event-stream" },
      signal: attempt.signal,
    });
    if (!res.ok) return { kind: "refused", status: res.status };
    if (!res.body) return { kind: "dropped" };

    let ended = false;
    const feed = createSseParser((data) => {
      const frame = parseFrame(data);
      if (!frame || ended) return;
      ended = isFinal(frame);
      emit(frame);
    });
    const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
    while (!ended) {
      const { done, value } = await reader.read();
      if (done) break;
      touch();
      feed(value);
    }
    return ended ? { kind: "ended" } : { kind: "dropped" };
  } catch (err) {
    if (stop.aborted) throw err;
    return { kind: "dropped" };
  } finally {
    clearTimeout(idle);
    stop.removeEventListener("abort", abort);
    attempt.abort();
  }
}

/**
 * Reads the conversation until the answer settles. `null` when it is still
 * unsettled after `staleMs`.
 */
async function readBack(reply: FollowedReply, signal: AbortSignal, timing: Timing): Promise<ReplyUpdate | null> {
  const until = Date.now() + timing.staleMs;
  let failures = 0;
  while (Date.now() < until) {
    await sleep(failures === 0 ? timing.pollMs : backoffDelay(failures, { baseMs: timing.pollMs }), signal);
    let detail: ConversationDetail;
    try {
      detail = await getConversation(reply.conversationId, signal);
    } catch (err) {
      if (signal.aborted) throw err;
      if (err instanceof ApiError && err.status === 401) return SIGNED_OUT;
      if (err instanceof ApiError && err.status === 404) return GONE;
      failures += 1;
      if (failures >= timing.maxFailures) return LOST;
      continue;
    }
    failures = 0;
    const answer = detail.messages.find((m) => m.id === reply.replyId);
    if (!answer) return GONE;
    if (answer.status === "complete" || answer.status === "failed") {
      return {
        type: "settled",
        text: answer.content,
        citations: answer.citations,
        failed: answer.status === "failed",
        error: answer.error,
      };
    }
  }
  return null;
}

const FRAME_TYPES = new Set<string>(["sources", "token", "done", "error"]);

/** A frame this build understands, or `null` for anything else. */
function parseFrame(data: string): ChatFrame | null {
  try {
    const frame: unknown = JSON.parse(data);
    return typeof frame === "object" && frame !== null && "type" in frame && FRAME_TYPES.has(String(frame.type))
      ? (frame as ChatFrame)
      : null;
  } catch {
    return null;
  }
}

function sleep(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    const onAbort = () => {
      clearTimeout(timer);
      reject(signal.reason);
    };
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    if (signal.aborted) onAbort();
    else signal.addEventListener("abort", onAbort, { once: true });
  });
}

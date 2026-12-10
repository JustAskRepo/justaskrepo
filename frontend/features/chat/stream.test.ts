import { afterEach, describe, expect, it, vi } from "vitest";
import { followReply, isFinal, type ReplyUpdate, type Timing } from "@/features/chat/stream";
import type { ChatFrame, ChatMessage, ConversationDetail } from "@/types/api";

const REPLY = { url: "/api/chat/messages/r1/stream", conversationId: "c1", replyId: "r1" };
const FAST: Timing = { idleMs: 1000, pollMs: 1, staleMs: 1000, maxFailures: 2 };

const sources: ChatFrame = { type: "sources", citations: [] };
const token = (delta: string): ChatFrame => ({ type: "token", delta });
const done: ChatFrame = { type: "done", message_id: "r1" };

const sse = (...frames: object[]) =>
  new Response(frames.map((f) => `data: ${JSON.stringify(f)}\n\n`).join(""), {
    headers: { "Content-Type": "text/event-stream" },
  });

/** A stream that sends one frame, then stays open until the request is aborted. */
const silent = (signal: AbortSignal) =>
  new Response(
    new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new TextEncoder().encode(`data: ${JSON.stringify(sources)}\n\n`));
        signal.addEventListener("abort", () => controller.error(new DOMException("aborted", "AbortError")));
      },
    }),
  );

const answer = (status: ChatMessage["status"], content = ""): ConversationDetail => ({
  id: "c1",
  title: "t",
  repositories: [],
  updated_at: "2026-12-05T00:00:00Z",
  messages: [
    { id: "r1", role: "assistant", content, status, citations: [], error: null, created_at: "2026-12-05T00:00:00Z" },
  ],
});

/** Answers the stream URL with `stream` and the conversation URL with `conversation`, call by call. */
function serve(
  stream: (call: number, signal: AbortSignal) => Response,
  conversation: (call: number) => Response | Promise<Response> = () => Response.json(answer("pending")),
) {
  const calls = { stream: 0, conversation: 0 };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const signal = init?.signal ?? new AbortController().signal;
      return String(input) === REPLY.url ? stream(calls.stream++, signal) : conversation(calls.conversation++);
    }),
  );
  return calls;
}

function follow(timing: Partial<Timing> = {}): Promise<ReplyUpdate[]> {
  return new Promise((resolve) => {
    const seen: ReplyUpdate[] = [];
    followReply(
      REPLY,
      (update) => {
        seen.push(update);
        if (isFinal(update)) resolve(seen);
      },
      { ...FAST, ...timing },
    );
  });
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("followReply", () => {
  it("passes frames through until the answer is done", async () => {
    serve(() => sse(sources, token("Hel"), { type: "progress" }, token("lo"), done));
    expect(await follow()).toEqual([sources, token("Hel"), token("lo"), done]);
  });

  it.each([
    [401, "unauthorized"],
    [404, "not_found"],
    [500, "http_500"],
  ])("ends on a %i with code %s", async (status, code) => {
    serve(() => new Response(null, { status }));
    expect(await follow()).toEqual([expect.objectContaining({ type: "error", code })]);
  });

  it("reads the answer back when another request is writing it", async () => {
    const calls = serve(
      () => new Response(null, { status: 409 }),
      (n) => Response.json(n < 2 ? answer("streaming") : answer("complete", "Hello [1]")),
    );
    expect(await follow()).toEqual([
      { type: "elsewhere" },
      { type: "settled", text: "Hello [1]", citations: [], failed: false, error: null },
    ]);
    expect(calls.conversation).toBe(3);
  });

  it("reads the answer back when the stream drops or goes quiet", async () => {
    const settled = () => Response.json(answer("failed", "Hel"));
    serve(() => sse(sources, token("Hel")), settled);
    expect(await follow()).toEqual([
      sources,
      token("Hel"),
      { type: "elsewhere" },
      { type: "settled", text: "Hel", citations: [], failed: true, error: null },
    ]);

    serve((_, signal) => silent(signal), settled);
    expect((await follow({ idleMs: 20 })).map((u) => u.type)).toEqual(["sources", "elsewhere", "settled"]);
  });

  it("asks for the stream again once the answer has been unsettled too long", async () => {
    serve((n) => (n === 0 ? new Response(null, { status: 409 }) : sse(sources, token("Hi"), done)));
    expect(await follow({ staleMs: 10 })).toEqual([{ type: "elsewhere" }, sources, token("Hi"), done]);
  });

  it("says the answer is gone when its conversation is", async () => {
    serve(
      () => new Response(null, { status: 409 }),
      () => new Response(null, { status: 404 }),
    );
    expect((await follow()).at(-1)).toMatchObject({ type: "error", code: "not_found" });
  });

  it("gives up when the conversation can't be read", async () => {
    serve(
      () => new Response(null, { status: 409 }),
      () => Promise.reject(new TypeError("offline")),
    );
    expect((await follow()).at(-1)).toMatchObject({ type: "error", code: "connection" });
  });

  it("stops reporting once closed", async () => {
    let aborted = false;
    serve((_, signal) => {
      signal.addEventListener("abort", () => (aborted = true));
      return silent(signal);
    });
    const seen: ReplyUpdate[] = [];
    const close = followReply(REPLY, (u) => seen.push(u), FAST);
    await vi.waitFor(() => expect(seen).toEqual([sources]));
    close();
    await new Promise((r) => setTimeout(r, 20));
    expect(seen).toEqual([sources]);
    expect(aborted).toBe(true);
  });
});

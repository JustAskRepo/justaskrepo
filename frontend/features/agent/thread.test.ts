import { describe, expect, it } from "vitest";
import { applyFrame, pendingConfirm, reducer, toTurns } from "@/features/agent/thread";
import type { Block, Turn } from "@/features/agent/types";
import type { ChatCitation, ChatMessage, ConversationDetail } from "@/types/api";

type AnswerBlock = Extract<Block, { type: "answer" }>;

const agent = (id: string, blocks: Block[] = [], busy = true): Turn => ({ id, role: "agent", blocks, busy });
const user = (id: string): Turn => ({ id, role: "user", text: "q", repoId: null });
const waiting: AnswerBlock = { type: "answer", text: "", citations: [], state: "waiting" };
const citation: ChatCitation = {
  number: 1,
  repository: "acme/api",
  commit_sha: "abc",
  path: "src/main.rs",
  start_line: 1,
  end_line: 9,
};

describe("reducer", () => {
  it("pushes a turn to the end", () => {
    expect(reducer([user("u")], { type: "push", turn: agent("a") })).toEqual([user("u"), agent("a")]);
  });

  it("replaces the whole thread", () => {
    expect(reducer([user("u"), agent("a")], { type: "replace", turns: [agent("b")] })).toEqual([agent("b")]);
  });

  it("keeps only the named turn", () => {
    expect(reducer([user("u"), agent("a"), agent("b")], { type: "keep", id: "b" })).toEqual([agent("b")]);
  });

  it("settles an agent turn with its blocks and stops it being busy", () => {
    const blocks: Block[] = [{ type: "text", text: "done" }];
    expect(reducer([agent("a"), agent("b")], { type: "settle", id: "a", blocks })).toEqual([
      agent("a", blocks, false),
      agent("b"),
    ]);
  });

  it("folds a frame into the named turn's answer, leaving other blocks alone", () => {
    const note: Block = { type: "text", text: "note" };
    const next = reducer([agent("a", [note, waiting]), agent("b", [waiting])], {
      type: "frame",
      id: "a",
      frame: { type: "token", delta: "Hi" },
    });
    expect(next).toEqual([
      agent("a", [note, { ...waiting, state: "streaming", text: "Hi" }], false),
      agent("b", [waiting]),
    ]);
  });

  it("appends blocks to the named agent turn", () => {
    const signIn: Block = { type: "connect", target: "signin" };
    expect(reducer([agent("a", [waiting], false), user("u")], { type: "append", id: "a", blocks: [signIn] })).toEqual([
      agent("a", [waiting, signIn], false),
      user("u"),
    ]);
  });

  it("forgets a conversation in every history list, leaving the rest alone", () => {
    const row = (id: string) => ({ id, title: id, repositories: [], updated_at: "2026-12-05T00:00:00Z" });
    const history = (...ids: string[]): Block => ({ type: "conversations", items: ids.map(row) });
    const note: Block = { type: "text", text: "Your recent conversations" };
    const next = reducer([agent("a", [note, history("c1", "c2")], false), agent("b", [history("c1")], false)], {
      type: "forget",
      conversationId: "c1",
    });
    expect(next).toEqual([agent("a", [note, history("c2")], false), agent("b", [history()], false)]);
  });

  it("records the decision on the confirm block at that index only", () => {
    const confirm: Block = {
      type: "confirm",
      prompt: "Sure?",
      action: "Go",
      then: { kind: "refresh" },
      state: "pending",
    };
    const next = reducer([agent("a", [confirm, confirm], false)], {
      type: "decide",
      id: "a",
      index: 1,
      state: "declined",
    });
    expect(next).toEqual([agent("a", [confirm, { ...confirm, state: "declined" }], false)]);
  });
});

describe("applyFrame", () => {
  it("attaches the sources", () => {
    expect(applyFrame(waiting, { type: "sources", citations: [citation] }).citations).toEqual([citation]);
  });

  it("appends tokens and marks the answer streaming", () => {
    const once = applyFrame(waiting, { type: "token", delta: "Hello" });
    expect(applyFrame(once, { type: "token", delta: ", world" })).toEqual({
      ...waiting,
      state: "streaming",
      text: "Hello, world",
    });
  });

  it("finishes on done", () => {
    expect(applyFrame({ ...waiting, text: "x" }, { type: "done", message_id: "m" }).state).toBe("done");
  });

  it("fails with the server's message on error", () => {
    expect(applyFrame(waiting, { type: "error", code: "upstream", message: "Gemini is down" })).toEqual({
      ...waiting,
      state: "failed",
      error: "Gemini is down",
    });
  });

  const partial: AnswerBlock = { ...waiting, state: "streaming", text: "Hal" };

  it("keeps the partial text and adds a note while the answer is written elsewhere", () => {
    const elsewhere = applyFrame(partial, { type: "elsewhere" });
    expect(elsewhere).toMatchObject({ state: "streaming", text: "Hal", note: expect.stringContaining("Still being written") });
    expect(applyFrame(elsewhere, { type: "token", delta: "f" }).note).toBeUndefined();
  });

  it("replaces whatever streamed with the answer read back", () => {
    const settled = applyFrame(partial, {
      type: "settled",
      text: "Half [1]",
      citations: [citation],
      failed: true,
      error: "Cut off",
    });
    expect(settled).toEqual({ ...waiting, state: "failed", text: "Half [1]", citations: [citation], error: "Cut off" });
  });

  it("starts the text over when a new generation sends its sources", () => {
    expect(applyFrame(partial, { type: "sources", citations: [citation] })).toEqual({
      ...waiting,
      citations: [citation],
    });
  });
});

describe("toTurns", () => {
  const message = (over: Partial<ChatMessage>): ChatMessage => ({
    id: "m",
    role: "assistant",
    content: "answer",
    status: "complete",
    citations: [],
    error: null,
    created_at: "2026-12-05T00:00:00Z",
    ...over,
  });
  const conversation = (messages: ChatMessage[], repoIds = ["1"]): ConversationDetail => ({
    id: "c",
    title: "t",
    repositories: repoIds.map((id) => ({ repository_id: id, full_name: `acme/${id}` })),
    messages,
    updated_at: "2026-12-05T00:00:00Z",
  });
  const answerOf = (turn: Turn) => (turn.role === "agent" ? turn.blocks[0] : undefined);

  it.each<[ChatMessage["status"], AnswerBlock["state"]]>([
    ["complete", "done"],
    ["failed", "failed"],
    ["pending", "waiting"],
    ["streaming", "waiting"],
  ])("shows a %s answer as %s", (status, state) => {
    const [turn] = toTurns(conversation([message({ status })]));
    expect(answerOf(turn)).toMatchObject({ type: "answer", state });
  });

  it("keeps a failed answer's stored reason", () => {
    const [turn] = toTurns(conversation([message({ status: "failed", error: "Cut off" })]));
    expect(answerOf(turn)).toMatchObject({ error: "Cut off" });
  });

  it("marks an unfinished answer as still being written, with the reply to follow", () => {
    const [turn] = toTurns(conversation([message({ id: "r1", status: "pending", content: "" })]));
    expect(answerOf(turn)).toMatchObject({ note: expect.stringContaining("Still being written"), replyId: "r1" });
    const [settled] = toTurns(conversation([message({ status: "complete" })]));
    expect(answerOf(settled)).toMatchObject({ note: undefined });
  });

  it("tags questions with the repository only when there is exactly one", () => {
    const question = message({ role: "user", content: "why?" });
    expect(toTurns(conversation([question]))[0]).toMatchObject({ role: "user", text: "why?", repoId: "1" });
    expect(toTurns(conversation([question], ["1", "2"]))[0]).toMatchObject({ repoId: null });
  });
});

describe("pendingConfirm", () => {
  const then = { kind: "refresh" } as const;
  const confirm = (state: "pending" | "accepted" | "declined"): Block => ({
    type: "confirm",
    prompt: "Sure?",
    action: "Go",
    then,
    state,
  });

  it("finds a question still open in the latest agent turn", () => {
    const turns = [user("u"), agent("a", [{ type: "text", text: "hm" }, confirm("pending")], false)];
    expect(pendingConfirm(turns)).toEqual({ turnId: "a", index: 1, then });
  });

  it("ignores answered questions and ones something newer was said after", () => {
    expect(pendingConfirm([agent("a", [confirm("declined")], false)])).toBeNull();
    expect(pendingConfirm([agent("a", [confirm("pending")], false), user("u"), agent("b", [], true)])).toBeNull();
    expect(pendingConfirm([])).toBeNull();
  });
});

import { describe, expect, it } from "vitest";
import { applyFrame, reducer, toTurns } from "@/features/agent/thread";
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
    ["pending", "streaming"],
    ["streaming", "streaming"],
  ])("shows a %s answer as %s", (status, state) => {
    const [turn] = toTurns(conversation([message({ status })]));
    expect(answerOf(turn)).toMatchObject({ type: "answer", state });
  });

  it("keeps a failed answer's stored reason", () => {
    const [turn] = toTurns(conversation([message({ status: "failed", error: "Cut off" })]));
    expect(answerOf(turn)).toMatchObject({ error: "Cut off" });
  });

  it("says an unfinished answer is still being written", () => {
    const [turn] = toTurns(conversation([message({ status: "pending", content: "" })]));
    expect(answerOf(turn)).toMatchObject({ error: expect.stringContaining("Still being written") });
  });

  it("tags questions with the repository only when there is exactly one", () => {
    const question = message({ role: "user", content: "why?" });
    expect(toTurns(conversation([question]))[0]).toMatchObject({ role: "user", text: "why?", repoId: "1" });
    expect(toTurns(conversation([question], ["1", "2"]))[0]).toMatchObject({ repoId: null });
  });
});

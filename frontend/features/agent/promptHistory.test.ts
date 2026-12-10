import { describe, expect, it } from "vitest";
import { EMPTY_HISTORY, remember, step, type PromptHistory } from "@/features/agent/promptHistory";

const sent = (...prompts: string[]): PromptHistory => prompts.reduce(remember, EMPTY_HISTORY);

describe("prompt history", () => {
  it("walks back through sent prompts and forward to the draft", () => {
    let h = sent("one", "two");
    const up1 = step(h, "older", "half-typed");
    expect(up1?.value).toBe("two");
    h = up1!.history;
    const up2 = step(h, "older", "two");
    expect(up2?.value).toBe("one");
    h = up2!.history;
    expect(step(h, "older", "one")).toBeNull();
    const down1 = step(h, "newer", "one");
    expect(down1?.value).toBe("two");
    const down2 = step(down1!.history, "newer", "two");
    expect(down2?.value).toBe("half-typed");
    expect(down2?.history.cursor).toBeNull();
    expect(step(down2!.history, "newer", "half-typed")).toBeNull();
  });

  it("keeps a repeated prompt once and nothing to walk when empty", () => {
    expect(sent("a", "a", "b", "a").entries).toEqual(["a", "b", "a"]);
    expect(step(EMPTY_HISTORY, "older", "")).toBeNull();
  });

  it("forgets the oldest past fifty", () => {
    const many = sent(...Array.from({ length: 60 }, (_, i) => `p${i}`));
    expect(many.entries).toHaveLength(50);
    expect(many.entries[0]).toBe("p10");
  });
});

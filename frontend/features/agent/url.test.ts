import { describe, expect, it } from "vitest";
import { withConversation } from "@/features/agent/url";

describe("withConversation", () => {
  it("sets, replaces and removes the conversation, keeping everything else", () => {
    expect(withConversation("http://x.test/dashboard/", "abc")).toBe("/dashboard/?c=abc");
    expect(withConversation("http://x.test/dashboard/?q=hi&c=old#end", "new")).toBe("/dashboard/?q=hi&c=new#end");
    expect(withConversation("http://x.test/dashboard/?c=old&q=hi", null)).toBe("/dashboard/?q=hi");
  });
});

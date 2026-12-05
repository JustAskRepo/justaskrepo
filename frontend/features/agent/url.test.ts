import { describe, expect, it } from "vitest";
import { askHref, withConversation, withoutQuestion } from "@/features/agent/url";

describe("withConversation", () => {
  it("sets, replaces and removes the conversation, keeping everything else", () => {
    expect(withConversation("http://x.test/dashboard/", "abc")).toBe("/dashboard/?c=abc");
    expect(withConversation("http://x.test/dashboard/?q=hi&c=old#end", "new")).toBe("/dashboard/?q=hi&c=new#end");
    expect(withConversation("http://x.test/dashboard/?c=old&q=hi", null)).toBe("/dashboard/?q=hi");
  });
});

describe("askHref and withoutQuestion", () => {
  it("carries a question to the app, and drops it again", () => {
    expect(askHref("How does login work?")).toBe("/dashboard/?q=How+does+login+work%3F");
    expect(withoutQuestion("http://x.test/dashboard/?q=How+does+login+work%3F&c=abc")).toBe("/dashboard/?c=abc");
  });
});

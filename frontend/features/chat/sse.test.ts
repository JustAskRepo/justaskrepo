import { describe, expect, it } from "vitest";
import { createSseParser } from "@/features/chat/sse";

function parse(...chunks: string[]): string[] {
  const seen: string[] = [];
  const feed = createSseParser((data) => seen.push(data));
  chunks.forEach(feed);
  return seen;
}

describe("createSseParser", () => {
  it("dispatches on a blank line, however the text is chunked", () => {
    const stream = 'data: {"a":1}\n\ndata: {"b":2}\n\n';
    expect(parse(stream)).toEqual(['{"a":1}', '{"b":2}']);
    expect(parse(...stream.split(""))).toEqual(['{"a":1}', '{"b":2}']);
  });

  it("accepts CRLF and lone CR line endings, including a CRLF split across chunks", () => {
    expect(parse("data: one\r", "\n\r\ndata: two\r\r")).toEqual(["one", "two"]);
  });

  it("joins multi-line data with newlines and strips one leading space", () => {
    expect(parse("data:  first\ndata:second\n\n")).toEqual([" first\nsecond"]);
  });

  it("skips comments and named events, and dispatches an empty data line", () => {
    expect(parse(": keep-alive\n\nevent: ping\ndata: x\n\ndata:\n\n")).toEqual([""]);
  });

  it("holds an unfinished event until its blank line arrives", () => {
    expect(parse("data: half")).toEqual([]);
  });
});

import { describe, expect, it } from "vitest";
import { ApiError, NetworkError, apiError } from "@/lib/api-client";
import { describeError } from "@/lib/errors";

const said = (message: string) => ({ code: "x", message });

describe("describeError", () => {
  it.each([
    [401, "auth"],
    [403, "forbidden"],
    [404, "notFound"],
    [409, "rejected"],
    [422, "rejected"],
    [429, "rateLimit"],
    [503, "unavailable"],
    [500, "server"],
    [418, "unknown"],
  ])("files a %i under %s", (status, kind) => {
    expect(describeError(new ApiError(status, "/x")).kind).toBe(kind);
  });

  it("tells a dropped connection from a refusal", () => {
    expect(describeError(new NetworkError("/x")).kind).toBe("offline");
    expect(describeError(new Error("boom"))).toMatchObject({ kind: "unknown", detail: "boom" });
  });

  it("shows the server's reason for a rejected request as a sentence", () => {
    const conflict = new ApiError(409, "/x", said("conflict: the previous answer is still being written"));
    expect(describeError(conflict).body).toBe("The previous answer is still being written.");
    const invalid = new ApiError(422, "/x", said("validation failed: pick at least one repository to ask about"));
    expect(describeError(invalid).inline).toBe("Pick at least one repository to ask about.");
  });

  it("says how long to wait when the server does", () => {
    expect(describeError(new ApiError(429, "/x", null, 30)).body).toContain("Try again in 30 seconds.");
    expect(describeError(new ApiError(429, "/x", null, 90)).inline).toBe("Too many requests — try again in 2 minutes");
    expect(describeError(new ApiError(429, "/x")).body).toContain("Wait a moment");
  });
});

describe("apiError", () => {
  it("reads the server's body and Retry-After", async () => {
    const res = Response.json(
      { code: "rate_limited", message: "rate limit exceeded" },
      { status: 429, headers: { "Retry-After": "12" } },
    );
    const error = await apiError(res, "/chat/messages");
    expect(error).toMatchObject({ status: 429, body: { code: "rate_limited" }, retryAfterSecs: 12 });
    expect(error.message).toContain("rate limit exceeded");
  });

  it("copes with a body that isn't the server's", async () => {
    const error = await apiError(new Response("<html>Bad gateway</html>", { status: 502 }), "/x");
    expect(error).toMatchObject({ status: 502, body: null, retryAfterSecs: null });
  });
});

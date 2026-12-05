import { describe, expect, it } from "vitest";
import { SIGNED_OUT, failure, indexReport, names } from "@/features/agent/replies";
import { ApiError, NetworkError } from "@/lib/api-client";
import type { EnqueueIndexResponse, RepoSummary } from "@/types/api";

const repo = (id: string): RepoSummary => ({
  repository_id: id,
  owner_login: "acme",
  name: id,
  full_name: `acme/${id}`,
  is_private: false,
  default_branch: "main",
  current_index_status: "indexed",
  last_indexed_commit_sha: null,
  head_commit_sha: null,
  last_indexed_at: null,
});

const queued = (deduped = false): PromiseSettledResult<EnqueueIndexResponse> => ({
  status: "fulfilled",
  value: { job_id: "j", status: "queued", repository_id: "r", deduped },
});
const refused = (reason: unknown): PromiseSettledResult<EnqueueIndexResponse> => ({ status: "rejected", reason });

describe("names", () => {
  it("lists up to three, then counts", () => {
    expect(names([repo("a")])).toBe("acme/a");
    expect(names([repo("a"), repo("b"), repo("c")])).toBe("acme/a, acme/b and acme/c");
    expect(names(["a", "b", "c", "d"].map(repo))).toBe("4 repositories");
  });
});

describe("failure", () => {
  it("offers sign-in for an expired session and the error otherwise", () => {
    expect(failure(new ApiError(401, "/x"))).toEqual(SIGNED_OUT);
    expect(failure(new NetworkError("/x"))).toEqual([{ type: "error", error: expect.objectContaining({ kind: "offline" }) }]);
  });
});

describe("indexReport", () => {
  it("separates new jobs from ones already running, and follows both", () => {
    expect(indexReport([repo("a"), repo("b")], [queued(), queued(true)])).toEqual([
      { type: "text", text: "Queued acme/a." },
      { type: "text", text: "acme/b was already queued." },
      { type: "progress", repoIds: ["a", "b"] },
    ]);
  });

  it("names what failed, grouped by why", () => {
    const report = indexReport(
      [repo("a"), repo("b"), repo("c")],
      [refused(new ApiError(404, "/x")), refused(new ApiError(500, "/x")), refused(new ApiError(404, "/x"))],
    );
    expect(report).toEqual([
      { type: "text", text: "Couldn't queue acme/a and acme/c: not connected anymore." },
      { type: "text", text: "Couldn't queue acme/b: the server ran into a problem." },
    ]);
  });

  it("asks to sign in once when the session has gone", () => {
    const report = indexReport([repo("a"), repo("b")], [queued(), refused(new ApiError(401, "/x"))]);
    expect(report.slice(-2)).toEqual(SIGNED_OUT);
    expect(report[0]).toEqual({ type: "text", text: "Queued acme/a." });
  });
});

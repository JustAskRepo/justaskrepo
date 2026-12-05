import { describe, expect, it } from "vitest";
import { SIGNED_OUT, autoReindexReport, failure, indexReport, installReply, names } from "@/features/agent/replies";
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
  auto_reindex: false,
    indexed_branch: null,
});

const queued = (deduped = false, branch: string | null = null): PromiseSettledResult<EnqueueIndexResponse> => ({
  status: "fulfilled",
  value: { job_id: "j", status: "queued", repository_id: "r", deduped, branch },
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

  it("says which branch a job indexes when it isn't the default", () => {
    expect(indexReport([repo("a"), repo("b"), repo("c")], [queued(false, "dev"), queued(), queued(true, "main")])).toEqual([
      { type: "text", text: "Queued acme/b." },
      { type: "text", text: "Queued the dev branch of acme/a." },
      { type: "text", text: "acme/c was already queued on the main branch." },
      { type: "progress", repoIds: ["a", "b", "c"] },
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

describe("autoReindexReport", () => {
  const done: PromiseSettledResult<void> = { status: "fulfilled", value: undefined };
  const conflict = (message: string): PromiseRejectedResult => ({
    status: "rejected",
    reason: new ApiError(409, "/x", { code: "conflict", message }),
  });

  it("says what now keeps itself current, and shows it", () => {
    expect(autoReindexReport([repo("a")], true, [done])).toEqual([
      { type: "text", text: expect.stringContaining("acme/a will now re-index itself when its branch moves") },
      { type: "repos", repoIds: ["a"] },
    ]);
    expect(autoReindexReport([repo("a"), repo("b")], false, [done, done])[0]).toEqual({
      type: "text",
      text: expect.stringContaining("acme/a and acme/b will no longer re-index on their own"),
    });
  });

  it("gives the server's reason once, without a doubled stop", () => {
    const report = autoReindexReport([repo("a"), repo("b")], true, [
      conflict("conflict: index this repository first"),
      conflict("conflict: index this repository first"),
    ]);
    expect(report).toEqual([
      { type: "text", text: "Couldn't turn automatic re-indexing on for acme/a and acme/b: index this repository first." },
    ]);
  });
});

describe("installReply", () => {
  it("opens GitHub on the named repository", () => {
    const blocks = installReply("JustAskRepo/justaskrepo", null, [repo("a")]);
    expect(blocks.at(-1)).toEqual({ type: "connect", target: "install", repository: "JustAskRepo/justaskrepo" });
  });

  it("says a repository is already connected instead of installing again", () => {
    expect(installReply("ACME/a", null, [repo("a")])).toEqual([
      { type: "text", text: "acme/a is already connected." },
      { type: "repos", repoIds: ["a"] },
    ]);
  });

  it("explains a private App with no button GitHub would refuse", () => {
    const blocks = installReply("JustAskRepo/justaskrepo", { code: "app_private", app_owner: "aarya626" }, []);
    expect(blocks).toHaveLength(1);
    expect(blocks[0]).toMatchObject({ type: "text", text: expect.stringContaining("Make public") });
  });

  it("names a missing account, and falls back to the plain install for anything else", () => {
    expect(installReply("nobody/x", { code: "account_not_found" }, [])).toHaveLength(1);
    expect(installReply(null, null, null).at(-1)).toEqual({ type: "connect", target: "install" });
    expect(installReply("x", { code: "not_a_repository" }, []).at(-1)).toEqual({ type: "connect", target: "install" });
  });
});

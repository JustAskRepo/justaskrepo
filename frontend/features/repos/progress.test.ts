import { describe, expect, it } from "vitest";
import { countsLabel, progressOf, withStatuses } from "@/features/repos/progress";
import type { IndexJob, RepoStatus, RepoSummary } from "@/types/api";

const repo = (id: string, over: Partial<RepoSummary> = {}): RepoSummary => ({
  repository_id: id,
  owner_login: "acme",
  name: id,
  full_name: `acme/${id}`,
  is_private: false,
  default_branch: "main",
  current_index_status: "indexing",
  last_indexed_commit_sha: "old",
  head_commit_sha: "old",
  last_indexed_at: "2026-12-04T00:00:00Z",
  auto_reindex: false,
    indexed_branch: null,
  ...over,
});

const job = (over: Partial<IndexJob> = {}): IndexJob => ({
  id: "j",
  status: "running",
  current_stage: "embedding",
  pct: 42,
  chunk_count: null,
  reused_count: null,
  branch: null,
  ...over,
});

const status = (id: string, over: Partial<RepoStatus> = {}): RepoStatus => ({
  repository_id: id,
  current_index_status: "indexing",
  last_indexed_commit_sha: "old",
  head_commit_sha: "old",
  last_indexed_at: "2026-12-04T00:00:00Z",
  auto_reindex: false,
    indexed_branch: null,
  last_index_job: job(),
  ...over,
});

describe("progressOf", () => {
  it("reads the stage and percentage of the latest job", () => {
    expect(progressOf(status("a"))).toEqual({ stage: "embedding", pct: 42, chunks: null, reused: null });
  });

  it("has neither while the job waits, nor with no job at all", () => {
    expect(progressOf(status("a", { last_index_job: job({ status: "queued", current_stage: null, pct: undefined }) })))
      .toEqual({ stage: null, pct: null, chunks: null, reused: null });
    expect(progressOf(status("a", { last_index_job: null }))).toEqual({ stage: null, pct: null, chunks: null, reused: null });
  });
});

describe("withStatuses", () => {
  it("takes each polled repository's index fields from its status", () => {
    const done = status("a", { current_index_status: "indexed", last_indexed_commit_sha: "new", last_indexed_at: "2026-12-05T00:00:00Z" });
    const [a, b] = withStatuses([repo("a"), repo("b")], [done]);
    expect(a).toMatchObject({ current_index_status: "indexed", last_indexed_commit_sha: "new", last_indexed_at: "2026-12-05T00:00:00Z" });
    expect(b).toEqual(repo("b"));
  });

  it("picks up automatic re-indexing turned on elsewhere", () => {
    expect(withStatuses([repo("a")], [status("a", { auto_reindex: true })])[0].auto_reindex).toBe(true);
  });

  it("returns the same list when nothing changed", () => {
    const repos = [repo("a")];
    expect(withStatuses(repos, [status("a")])).toBe(repos);
  });
});

describe("countsLabel", () => {
  it("says how much was reused, or that everything was embedded", () => {
    expect(countsLabel({ stage: null, pct: null, chunks: 19, reused: 17 })).toBe("17 of 19 chunks reused");
    expect(countsLabel({ stage: null, pct: null, chunks: 19, reused: 0 })).toBe("19 chunks embedded");
    expect(countsLabel({ stage: "embedding", pct: 40, chunks: null, reused: null })).toBeNull();
  });
});

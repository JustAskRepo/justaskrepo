import { describe, expect, it } from "vitest";
import { fromWire, mentionedRepos, parseIntent } from "@/features/agent/intents";
import type { Intent } from "@/features/agent/types";
import type { IndexStatus, RepoSummary, WireIntent } from "@/types/api";

function repo(id: string, fullName: string, status: IndexStatus = "indexed"): RepoSummary {
  const [owner, name] = fullName.split("/");
  return {
    repository_id: id,
    owner_login: owner,
    name,
    full_name: fullName,
    is_private: false,
    default_branch: "main",
    current_index_status: status,
    last_indexed_commit_sha: null,
    head_commit_sha: null,
    last_indexed_at: null,
    auto_reindex: false,
  };
}

const repos = [repo("1", "acme/api"), repo("2", "acme/web", "stale"), repo("3", "acme/docs", "never_indexed")];

describe("fromWire", () => {
  it.each<[WireIntent, Intent]>([
    [{ kind: "list", filter: "stale" }, { kind: "list", filter: "stale" }],
    [{ kind: "status", repository_ids: ["1"] }, { kind: "status", repoIds: ["1"] }],
    [{ kind: "index", repository_ids: ["1"] }, { kind: "index", repoIds: ["1"], confirmed: false }],
    [
      { kind: "set_auto_reindex", repository_ids: ["1"], enabled: true },
      { kind: "autoReindex", repoIds: ["1"], enabled: true },
    ],
    [{ kind: "ask", repository_ids: ["1"], question: "how?" }, { kind: "ask", repoIds: ["1"], question: "how?" }],
    [{ kind: "new_chat" }, { kind: "newChat" }],
    [{ kind: "open_conversation", conversation_id: "c1" }, { kind: "openChat", conversationId: "c1" }],
    [
      { kind: "delete_conversation", conversation_id: null },
      { kind: "deleteChat", conversationId: null, confirmed: false },
    ],
    [{ kind: "reply", text: "hello" }, { kind: "say", text: "hello" }],
    [{ kind: "install" }, { kind: "install" }],
    [{ kind: "refresh" }, { kind: "refresh" }],
    [{ kind: "history" }, { kind: "history" }],
  ])("maps %j", (wire, intent) => {
    expect(fromWire(wire)).toEqual(intent);
  });

  it("returns null for a kind it does not know", () => {
    expect(fromWire({ kind: "retry_answer" } as unknown as WireIntent)).toBeNull();
  });
});

describe("parseIntent", () => {
  // Focused on acme/web, with conversation "open-1" open.
  it.each<[string, Intent]>([
    ["help", { kind: "help" }],
    ["what can you do", { kind: "help" }],
    ["add a repo", { kind: "install" }],
    ["install the github app", { kind: "install" }],
    ["refresh", { kind: "refresh" }],
    ["sync", { kind: "refresh" }],
    ["new chat", { kind: "newChat" }],
    ["start over", { kind: "newChat" }],
    ["delete this conversation", { kind: "deleteChat", conversationId: "open-1", confirmed: false }],
    ["history", { kind: "history" }],
    ["show my past conversations", { kind: "history" }],
    ["index @acme/api", { kind: "index", repoIds: ["1"], confirmed: false }],
    ["re-index stale", { kind: "index", repoIds: ["2"], confirmed: false }],
    ["reindex everything", { kind: "index", repoIds: ["1", "2", "3"], confirmed: false }],
    ["keep @api up to date", { kind: "autoReindex", repoIds: ["1"], enabled: true }],
    ["turn on auto re-index", { kind: "autoReindex", repoIds: ["2"], enabled: true }],
    ["stop auto-reindexing @api", { kind: "autoReindex", repoIds: ["1"], enabled: false }],
    ["turn off automatic reindexing for everything", { kind: "autoReindex", repoIds: ["1", "2"], enabled: false }],
    ["auto reindex @api", { kind: "say", text: "Should automatic re-indexing be on or off?" }],
    ["status of @api", { kind: "status", repoIds: ["1"] }],
    ["list my repos", { kind: "list", filter: "all" }],
    ["which ones are stale", { kind: "list", filter: "stale" }],
    ["show failed", { kind: "list", filter: "failed" }],
    [
      "how does auth work in @acme/api?",
      { kind: "ask", repoIds: ["1"], question: "how does auth work in @acme/api?" },
    ],
    ["where is the router defined", { kind: "ask", repoIds: ["2"], question: "where is the router defined" }],
  ])("%s", (prompt, intent) => {
    expect(parseIntent(prompt, repos, "2", "open-1")).toEqual(intent);
  });

  it("asks which repository when nothing is mentioned or focused", () => {
    expect(parseIntent("where is main", repos, null)).toEqual({ kind: "ask", repoIds: [], question: "where is main" });
  });
});

describe("mentionedRepos", () => {
  it("prefers @mentions over bare names", () => {
    expect(mentionedRepos("compare @api with web", repos)).toEqual(["1"]);
  });

  it("reads bare names when nothing is mentioned", () => {
    expect(mentionedRepos("how does web call api", repos)).toEqual(["1", "2"]);
  });

  it("does not match a name inside a longer hyphenated one", () => {
    expect(mentionedRepos("the api-gateway service", repos)).toEqual([]);
  });
});

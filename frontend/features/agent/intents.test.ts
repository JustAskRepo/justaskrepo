import { describe, expect, it } from "vitest";
import { branchFor, branchIn, confirmReply, fromWire, mentionedRepos, namedRepository, parseIntent } from "@/features/agent/intents";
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
    indexed_branch: null,
  };
}

const repos = [repo("1", "acme/api"), repo("2", "acme/web", "stale"), repo("3", "acme/docs", "never_indexed")];

describe("fromWire", () => {
  it.each<[WireIntent, Intent]>([
    [{ kind: "list", filter: "stale" }, { kind: "list", filter: "stale" }],
    [{ kind: "status", repository_ids: ["1"] }, { kind: "status", repoIds: ["1"] }],
    [{ kind: "index", repository_ids: ["1"] }, { kind: "index", repoIds: ["1"], branch: null, confirmed: false }],
    [{ kind: "retry_answer", conversation_id: "c" }, { kind: "retry", conversationId: "c" }],
    [{ kind: "sign_out", everywhere: true }, { kind: "signOut", everywhere: true, confirmed: false }],
    [
      { kind: "index", repository_ids: ["1"], branch: "dev" },
      { kind: "index", repoIds: ["1"], branch: "dev", confirmed: false },
    ],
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
    [{ kind: "install" }, { kind: "install", repository: null, problem: null }],
    [
      { kind: "install", repository: "JustAskRepo/justaskrepo", problem: { code: "app_private", app_owner: "aarya626" } },
      { kind: "install", repository: "JustAskRepo/justaskrepo", problem: { code: "app_private", app_owner: "aarya626" } },
    ],
    [{ kind: "refresh" }, { kind: "refresh" }],
    [{ kind: "history" }, { kind: "history" }],
  ])("maps %j", (wire, intent) => {
    expect(fromWire(wire)).toEqual(intent);
  });

  it("returns null for a kind it does not know", () => {
    expect(fromWire({ kind: "summon_dragon" } as unknown as WireIntent)).toBeNull();
  });
});

describe("parseIntent", () => {
  // Focused on acme/web, with conversation "open-1" open.
  it.each<[string, Intent]>([
    ["help", { kind: "help" }],
    ["what can you do", { kind: "help" }],
    ["add a repo", { kind: "install", repository: null, problem: null }],
    ["install the github app", { kind: "install", repository: null, problem: null }],
    ["https://github.com/JustAskRepo/justaskrepo install this repo", { kind: "install", repository: "JustAskRepo/justaskrepo", problem: null }],
    ["install github.com/acme/api.git please", { kind: "install", repository: "acme/api", problem: null }],
    ["add acme/web-app.", { kind: "install", repository: "acme/web-app", problem: null }],
    ["refresh", { kind: "refresh" }],
    ["sync", { kind: "refresh" }],
    ["new chat", { kind: "newChat" }],
    ["try again", { kind: "retry", conversationId: "open-1" }],
    ["sign out", { kind: "signOut", everywhere: false, confirmed: false }],
    ["log me out of all devices", { kind: "signOut", everywhere: true, confirmed: false }],
    ["logout everywhere", { kind: "signOut", everywhere: true, confirmed: false }],
    ["Retry please!", { kind: "retry", conversationId: "open-1" }],
    ["try again with the tests", { kind: "ask", repoIds: ["2"], question: "try again with the tests" }],
    ["start over", { kind: "newChat" }],
    ["delete this conversation", { kind: "deleteChat", conversationId: "open-1", confirmed: false }],
    ["history", { kind: "history" }],
    ["show my past conversations", { kind: "history" }],
    ["index @acme/api", { kind: "index", repoIds: ["1"], branch: null, confirmed: false }],
    ["re-index stale", { kind: "index", repoIds: ["2"], branch: null, confirmed: false }],
    ["reindex everything", { kind: "index", repoIds: ["1", "2", "3"], branch: null, confirmed: false }],
    ["index the dev branch of @api", { kind: "index", repoIds: ["1"], branch: "dev", confirmed: false }],
    ["index the default branch", { kind: "index", repoIds: ["2"], branch: "default", confirmed: false }],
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

describe("branchIn", () => {
  it.each<[string, string | null]>([
    ["index the dev branch of @acme/api", "dev"],
    ["index @acme/api's Release/2.0 branch", "Release/2.0"],
    ["re-index branch feature/login.", "feature/login"],
    ["index the branch named hotfix-1", "hotfix-1"],
    ["index the Default branch", "default"],
    ["index the branch of @acme/api", null],
    ["re-index @acme/branch", null],
    ["re-index @api", null],
  ])("%s", (prompt, branch) => {
    expect(branchIn(prompt)).toBe(branch);
  });
});

describe("branchFor", () => {
  const api = repo("1", "acme/api");
  it("keeps the indexed branch, names the default, and passes a name through", () => {
    expect(branchFor(api, null)).toBeUndefined();
    expect(branchFor(api, "default")).toBe("main");
    expect(branchFor(api, "dev")).toBe("dev");
  });
});

describe("confirmReply", () => {
  it.each<[string, "yes" | "no" | null]>([
    ["yes", "yes"],
    ["Yes!", "yes"],
    ["ok.", "yes"],
    ["go ahead", "yes"],
    ["re-index it", "yes"],
    ["no", "no"],
    ["Nope", "no"],
    ["never mind", "no"],
    ["cancel", "no"],
    ["yes, but only @api", null],
    ["no idea how auth works", null],
    ["index @web", null],
  ])("%s", (reply, answer) => {
    expect(confirmReply(reply)).toBe(answer);
  });
});

describe("namedRepository", () => {
  it("reads links and owner/name, never an @mention", () => {
    expect(namedRepository("<https://www.github.com/acme/api/tree/main>")).toBe("acme/api");
    expect(namedRepository("install @acme/api")).toBeNull();
    expect(namedRepository("install the app")).toBeNull();
  });
});

import { needsAttention } from "@/features/repos/status";
import type { RepoSummary, WireIntent } from "@/types/api";
import type { Intent, RepoFilter } from "@/features/agent/types";

/**
 * Local, keyword-based fallback for the backend router. Deliberately dumb and
 * deterministic: it answers when the router is slow or down, and handles
 * `help` instantly.
 */

/**
 * The router's answer in the shape the agent acts on. `null` for a kind this
 * build does not know, so a newer backend falls back to local parsing.
 */
export function fromWire(wire: WireIntent): Intent | null {
  switch (wire.kind) {
    case "list":
      return { kind: "list", filter: wire.filter };
    case "status":
      return { kind: "status", repoIds: wire.repository_ids };
    case "index":
      return { kind: "index", repoIds: wire.repository_ids, branch: wire.branch ?? null, confirmed: false };
    case "set_auto_reindex":
      return { kind: "autoReindex", repoIds: wire.repository_ids, enabled: wire.enabled };
    case "ask":
      return { kind: "ask", repoIds: wire.repository_ids, question: wire.question };
    case "new_chat":
      return { kind: "newChat" };
    case "open_conversation":
      return { kind: "openChat", conversationId: wire.conversation_id };
    case "delete_conversation":
      return { kind: "deleteChat", conversationId: wire.conversation_id, confirmed: false };
    case "retry_answer":
      return { kind: "retry", conversationId: wire.conversation_id };
    case "sign_out":
      return { kind: "signOut", everywhere: wire.everywhere, confirmed: false };
    case "reply":
      return { kind: "say", text: wire.text };
    case "install":
      return { kind: "install", repository: wire.repository ?? null, problem: wire.problem ?? null };
    case "refresh":
    case "history":
      return { kind: wire.kind };
    default:
      return null;
  }
}

const GITHUB_LINK = /(?:https?:\/\/)?(?:www\.)?github\.com\/([a-z\d-]+)\/([\w.-]+)/i;
const OWNER_NAME = /(?<![@\w./-])([a-z\d][a-z\d-]*)\/([\w.-]+)/i;

/**
 * A GitHub repository the text names, by link or as `owner/name`, written
 * `owner/name`. `@mentions` are repositories already connected, so not this.
 */
export function namedRepository(text: string): string | null {
  const [, owner, raw] = text.match(GITHUB_LINK) ?? text.match(OWNER_NAME) ?? [];
  const name = raw?.replace(/[.]+$/, "").replace(/\.git$/i, "");
  return owner && name ? `${owner}/${name}` : null;
}

const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

function namePattern(name: string): RegExp {
  return new RegExp(`(?<![\\w-])${escape(name.toLowerCase())}(?![\\w-])`);
}

export function findRepo(token: string, repos: readonly RepoSummary[]): RepoSummary | undefined {
  const t = token.toLowerCase();
  return (
    repos.find((r) => r.full_name.toLowerCase() === t) ??
    repos.find((r) => r.name.toLowerCase() === t)
  );
}

/** `@mentions` win; bare repo names are only read when there are none. */
export function mentionedRepos(text: string, repos: readonly RepoSummary[]): string[] {
  const ids = new Set<string>();
  for (const [, token] of text.matchAll(/@([\w.-]+(?:\/[\w.-]+)?)/g)) {
    const repo = findRepo(token, repos);
    if (repo) ids.add(repo.repository_id);
  }
  if (ids.size > 0) return [...ids];

  const lower = text.toLowerCase();
  for (const repo of repos) {
    if (namePattern(repo.full_name).test(lower) || namePattern(repo.name).test(lower)) {
      ids.add(repo.repository_id);
    }
  }
  return [...ids];
}

function filterIn(t: string): RepoFilter | null {
  if (/\bstale\b/.test(t)) return "stale";
  if (/\bfail(ed|ing)?\b/.test(t)) return "failed";
  if (/\b(never|unindexed|not indexed)\b/.test(t)) return "never_indexed";
  if (/\b(attention|outdated|behind|broken)\b/.test(t)) return "attention";
  if (/\b(in progress|running|queued)\b/.test(t)) return "indexing";
  return null;
}

/** Words that sit where a branch name would and are not one: "the branch of", "a branch". */
const NOT_BRANCHES = new Set([
  ...["the", "a", "an", "this", "that", "its", "which", "same", "current", "another", "other"],
  ...["of", "to", "for", "on", "in", "named", "called"],
  ...["index", "reindex", "re-index", "rebuild", "use", "switch", "follow", "track"],
]);

/**
 * A branch the prompt names — "the dev branch", "branch release/2" — as
 * written, or `"default"` for the default branch. Mentions are dropped first
 * so `@owner/repo` is never read as one.
 */
export function branchIn(text: string): string | null {
  const plain = text.replace(/@\S+/g, " ");
  for (const pattern of [/\b(?:the\s+)?(\w[\w./-]*)\s+branch\b/i, /\bbranch\s+(?:named\s+|called\s+)?(\w[\w./-]*)/i]) {
    const name = plain.match(pattern)?.[1]?.replace(/[./]+$/, "");
    if (name && !NOT_BRANCHES.has(name.toLowerCase())) {
      return name.toLowerCase() === "default" ? "default" : name;
    }
  }
  return null;
}

/** The `branch` to send for one repository: none to keep its own, its real name for "default". */
export function branchFor(repo: RepoSummary, branch: string | null): string | undefined {
  if (branch === null) return undefined;
  return branch === "default" ? repo.default_branch : branch;
}

export function matchesFilter(repo: RepoSummary, filter: RepoFilter): boolean {
  if (filter === "all") return true;
  if (filter === "attention") return needsAttention(repo.current_index_status);
  if (filter === "indexing") {
    return repo.current_index_status === "indexing" || repo.current_index_status === "queued";
  }
  return repo.current_index_status === filter;
}

/**
 * A typed answer to a pending confirmation, or `null` for anything else, which
 * is then routed like any prompt. Anchored to the whole message, so "yes, but
 * only @api" is a new request rather than a yes.
 */
export function confirmReply(text: string): "yes" | "no" | null {
  const t = text.toLowerCase().trim().replace(/[.!\s]+$/, "");
  if (/^(y|yes|yeah|yep|yup|sure|ok|okay|go|go ahead|do it|confirm|please do|yes please|(re-?)?index( it| them)?|delete( it)?)$/.test(t)) {
    return "yes";
  }
  if (/^(n|no|nope|nah|cancel|stop|don'?t|no thanks|never ?mind|skip( it)?|leave it)$/.test(t)) return "no";
  return null;
}

export function parseIntent(
  text: string,
  repos: readonly RepoSummary[],
  contextRepoId: string | null,
  openConversationId: string | null = null,
): Intent {
  const t = text.toLowerCase().trim();
  const mentioned = mentionedRepos(text, repos);
  const target = mentioned.length > 0 ? mentioned : contextRepoId ? [contextRepoId] : [];
  const filter = filterIn(t);

  if (/^(help|\?|what can you do)/.test(t)) return { kind: "help" };

  const named = /\b(add|install|connect)\b/.test(t) ? namedRepository(text) : null;
  if (named) return { kind: "install", repository: named, problem: null };
  if (/\b(add|install|connect)\b.*\b(repos?|repositor\w*|github app|app)\b/.test(t)) {
    return { kind: "install", repository: null, problem: null };
  }

  if (/^(refresh|sync|reload)\b/.test(t)) return { kind: "refresh" };

  if (/^(new (chat|conversation|thread)|start (over|fresh)|clear|reset)\b/.test(t)) return { kind: "newChat" };

  if (/^(please )?(sign|log) ?(me )?out\b|^logout\b/.test(t)) {
    return { kind: "signOut", everywhere: /\b(everywhere|all (my )?(devices|sessions)|every (device|session))\b/.test(t), confirmed: false };
  }

  // The whole message: "try again with the tests" is a new question.
  if (/^(please )?(try (that |it )?again|retry|regenerate|again)( please)?[.!]*$/.test(t)) {
    return { kind: "retry", conversationId: openConversationId };
  }

  if (/^(delete|remove|forget|erase)\b.*\b(chat|conversation|thread)\b/.test(t)) {
    return { kind: "deleteChat", conversationId: openConversationId, confirmed: false };
  }

  if (
    /^(show |list |open )?(my )?(chat )?(history|conversations|chats|past (chats|conversations|questions)|previous (chats|conversations|questions))\b/.test(t)
  ) {
    return { kind: "history" };
  }

  // Before indexing: "auto re-index" says re-index too.
  if (/\bauto(matic(ally)?)?[- ]?re-?index/.test(t) || /\b(keep|stay)s?\b.*\bup[- ]to[- ]date\b/.test(t)) {
    const off = /\b(off|stop|disable|don'?t|no longer|never)\b/.test(t);
    const on = /\b(on|enable|start|keep|stay)\b/.test(t);
    if (!off && !on) return { kind: "say", text: "Should automatic re-indexing be on or off?" };
    const repoIds = /\b(all|everything|every repo)\b/.test(t)
      ? repos.filter((r) => r.current_index_status !== "never_indexed").map((r) => r.repository_id)
      : target;
    return { kind: "autoReindex", repoIds, enabled: !off };
  }

  if (/^(please\s+)?(re-?index|index|rebuild|re-?run)\b/.test(t) || /\bre-?index\b/.test(t)) {
    const repoIds =
      /\b(all|everything|every repo)\b/.test(t)
        ? repos.map((r) => r.repository_id)
        : filter && mentioned.length === 0
          ? repos.filter((r) => matchesFilter(r, filter)).map((r) => r.repository_id)
          : target;
    return { kind: "index", repoIds, branch: branchIn(text), confirmed: false };
  }

  const asksStatus = /\b(status|progress|state)\b|\bis\b.*\bindexed\b|\bhow('s| is)\b.*\b(doing|going)\b/.test(t);
  if (asksStatus && target.length > 0) return { kind: "status", repoIds: target };

  if (/\b(repos|repositories|list)\b/.test(t) || (filter && mentioned.length === 0) || asksStatus) {
    return { kind: "list", filter: filter ?? "all" };
  }

  return { kind: "ask", repoIds: target, question: text.trim() };
}

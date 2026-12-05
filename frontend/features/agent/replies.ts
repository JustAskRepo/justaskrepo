import { describeError } from "@/lib/errors";
import type { Block } from "@/features/agent/types";
import type { EnqueueIndexResponse, RepoSummary } from "@/types/api";

/** Pieces the agent's replies are built from, kept pure so they can be tested. */

export const text = (t: string): Block => ({ type: "text", text: t });

export const plural = (n: number, word: string) =>
  `${n} ${n === 1 ? word : word.endsWith("y") ? `${word.slice(0, -1)}ies` : `${word}s`}`;

/** "a", "a and b", "a, b and c"; past three, a count. */
export function names(repos: RepoSummary[]): string {
  const all = repos.map((r) => r.full_name);
  if (all.length > 3) return plural(all.length, "repository");
  return all.length <= 1 ? all.join("") : `${all.slice(0, -1).join(", ")} and ${all.at(-1)}`;
}

export const SIGNED_OUT: Block[] = [text("You're signed out."), { type: "connect", target: "signin" }];

/** What a failed action shows: sign-in when the session is gone, the error otherwise. */
export function failure(err: unknown): Block[] {
  const error = describeError(err);
  return error.kind === "auth" ? SIGNED_OUT : [{ type: "error", error }];
}

const lowerFirst = (s: string) => s.charAt(0).toLowerCase() + s.slice(1);

/** What became of each repository asked to be indexed, failures grouped by reason. */
export function indexReport(
  targets: RepoSummary[],
  results: PromiseSettledResult<EnqueueIndexResponse>[],
): Block[] {
  const started: RepoSummary[] = [];
  const already: RepoSummary[] = [];
  const failed = new Map<string, RepoSummary[]>();
  let signedOut = false;

  targets.forEach((repo, i) => {
    const result = results[i];
    if (result.status === "fulfilled") {
      (result.value.deduped ? already : started).push(repo);
      return;
    }
    const error = describeError(result.reason);
    if (error.kind === "auth") {
      signedOut = true;
      return;
    }
    const reason = error.kind === "notFound" ? "not connected anymore" : lowerFirst(error.inline);
    failed.set(reason, [...(failed.get(reason) ?? []), repo]);
  });

  const blocks: Block[] = [];
  if (started.length > 0) blocks.push(text(`Queued ${names(started)}.`));
  if (already.length > 0) {
    blocks.push(text(`${names(already)} ${already.length === 1 ? "was" : "were"} already queued.`));
  }
  const indexing = [...started, ...already].map((r) => r.repository_id);
  if (indexing.length > 0) blocks.push({ type: "progress", repoIds: indexing });
  for (const [reason, repos] of failed) blocks.push(text(`Couldn't queue ${names(repos)}: ${reason}.`));
  return signedOut ? [...blocks, ...SIGNED_OUT] : blocks;
}

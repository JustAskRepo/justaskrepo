import { describeError } from "@/lib/errors";
import type { Block } from "@/features/agent/types";
import type { EnqueueIndexResponse, InstallProblem, RepoSummary } from "@/types/api";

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

/** A reason to follow a colon: lower-case first letter, no closing stop. */
const clause = (s: string) => (s.charAt(0).toLowerCase() + s.slice(1)).replace(/[.!?]$/, "");

/** Each repository's result, with the failures grouped by reason. */
function outcomes<T>(targets: RepoSummary[], results: PromiseSettledResult<T>[]) {
  const done: { repo: RepoSummary; value: T }[] = [];
  const failed = new Map<string, RepoSummary[]>();
  let signedOut = false;
  targets.forEach((repo, i) => {
    const result = results[i];
    if (result.status === "fulfilled") {
      done.push({ repo, value: result.value });
      return;
    }
    const error = describeError(result.reason);
    if (error.kind === "auth") {
      signedOut = true;
      return;
    }
    const reason = error.kind === "notFound" ? "not connected anymore" : clause(error.inline);
    failed.set(reason, [...(failed.get(reason) ?? []), repo]);
  });
  return { done, failed, signedOut };
}

/** Repositories grouped by the branch their job indexes, `null` (default) first. */
function byBranch(items: { repo: RepoSummary; value: EnqueueIndexResponse }[]): Map<string | null, RepoSummary[]> {
  const groups = new Map<string | null, RepoSummary[]>();
  for (const { repo, value } of [...items].sort((a, b) => (a.value.branch ?? "").localeCompare(b.value.branch ?? ""))) {
    groups.set(value.branch, [...(groups.get(value.branch) ?? []), repo]);
  }
  return groups;
}

/** What became of each repository asked to be indexed, failures grouped by reason. */
export function indexReport(
  targets: RepoSummary[],
  results: PromiseSettledResult<EnqueueIndexResponse>[],
): Block[] {
  const { done, failed, signedOut } = outcomes(targets, results);
  const started = done.filter((d) => !d.value.deduped);
  const already = done.filter((d) => d.value.deduped);

  const blocks: Block[] = [];
  for (const [branch, repos] of byBranch(started)) {
    blocks.push(text(`Queued ${branch === null ? "" : `the ${branch} branch of `}${names(repos)}.`));
  }
  for (const [branch, repos] of byBranch(already)) {
    const was = repos.length === 1 ? "was" : "were";
    blocks.push(text(`${names(repos)} ${was} already queued${branch === null ? "" : ` on the ${branch} branch`}.`));
  }
  const indexing = [...started, ...already].map((d) => d.repo.repository_id);
  if (indexing.length > 0) blocks.push({ type: "progress", repoIds: indexing });
  for (const [reason, repos] of failed) blocks.push(text(`Couldn't queue ${names(repos)}: ${reason}.`));
  return signedOut ? [...blocks, ...SIGNED_OUT] : blocks;
}

/** What became of turning automatic re-indexing on or off, failures grouped by reason. */
export function autoReindexReport(
  targets: RepoSummary[],
  enabled: boolean,
  results: PromiseSettledResult<void>[],
): Block[] {
  const { done, failed, signedOut } = outcomes(targets, results);
  const set = done.map((d) => d.repo);
  const blocks: Block[] = [];
  if (set.length > 0) {
    const one = set.length === 1;
    blocks.push(
      text(
        enabled
          ? `${names(set)} will now re-index ${one ? "itself" : "themselves"} when ${one ? "its branch moves" : "their branches move"}, once the pushes settle. Unchanged code keeps its embeddings.`
          : `${names(set)} will no longer re-index on ${one ? "its" : "their"} own. Say "re-index" when you want ${one ? "it" : "them"} current.`,
      ),
      { type: "repos", repoIds: set.map((r) => r.repository_id) },
    );
  }
  for (const [reason, repos] of failed) {
    blocks.push(text(`Couldn't turn automatic re-indexing ${enabled ? "on" : "off"} for ${names(repos)}: ${reason}.`));
  }
  return signedOut ? [...blocks, ...SIGNED_OUT] : blocks;
}

/** What "install the App" says: for a named repository, whether GitHub will take it there. */
export function installReply(
  repository: string | null,
  problem: InstallProblem | null,
  repos: readonly RepoSummary[] | null,
): Block[] {
  const general: Block = { type: "connect", target: "install" };
  if (repository === null || problem?.code === "not_a_repository") {
    return [
      text(
        repository === null
          ? "Repositories are added on GitHub. Install the app on the ones you want and they'll show up here."
          : "That doesn't look like a GitHub repository. Paste its link, like https://github.com/owner/name, or install the app and pick it on GitHub.",
      ),
      general,
    ];
  }
  const connected = repos?.find((r) => r.full_name.toLowerCase() === repository.toLowerCase());
  if (connected) {
    return [text(`${connected.full_name} is already connected.`), { type: "repos", repoIds: [connected.repository_id] }];
  }
  const owner = repository.split("/")[0];
  switch (problem?.code) {
    case "account_not_found":
      return [text(`GitHub has no account or repository named ${repository}. Check the link and try again.`)];
    case "app_private":
      return [
        text(
          `The app is private to ${problem.app_owner}, so GitHub will only install it on ${problem.app_owner}'s repositories, not on ${owner}'s. To add ${repository}, make the app public in its GitHub settings (Advanced → Make public), then ask again.`,
        ),
      ];
    default:
      return [
        text(`Install the app on ${repository}: GitHub opens with ${owner} and the repository already chosen. Once you save it there, it shows up here.`),
        { type: "connect", target: "install", repository },
      ];
  }
}

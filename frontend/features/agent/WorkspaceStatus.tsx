import { isActive, needsAttention } from "@/features/repos/status";
import { describeError } from "@/lib/errors";
import type { RepoSummary } from "@/types/api";

/** One line of ambient state in the header, in place of a stats dashboard. */
export default function WorkspaceStatus({
  repos,
  error,
}: {
  repos: RepoSummary[] | null;
  error: Error | null;
}) {
  let dot = "bg-muted";
  let label = "Connecting";

  if (error && describeError(error).kind !== "auth") {
    const friendly = describeError(error);
    dot = friendly.kind === "offline" ? "bg-danger" : "bg-warn";
    label = friendly.inline;
  } else if (repos) {
    const busy = repos.filter((r) => isActive(r.current_index_status)).length;
    const attention = repos.filter((r) => needsAttention(r.current_index_status)).length;
    const parts = [`${repos.length} ${repos.length === 1 ? "repo" : "repos"}`];
    if (busy > 0) parts.push(`${busy} indexing`);
    if (attention > 0) parts.push(`${attention} need attention`);
    dot = busy > 0 ? "bg-accent-2" : attention > 0 ? "bg-warn" : "bg-ok";
    label = parts.join(" · ");
  } else if (error) {
    return null;
  }

  return (
    <span role="status" className="flex items-center gap-2 text-xs text-muted">
      <span className={`h-1.5 w-1.5 rounded-full ${dot}`} aria-hidden="true" />
      {label}
    </span>
  );
}

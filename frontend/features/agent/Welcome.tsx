import GitHubButton from "@/components/github-button";
import InstallAppButton from "@/components/install-app-button";
import { needsAttention } from "@/features/repos/status";
import { describeError } from "@/lib/errors";
import type { RepoSummary } from "@/types/api";

function suggestionsFor(repos: RepoSummary[]): string[] {
  const out: string[] = [];
  const attention = repos.filter((r) => needsAttention(r.current_index_status));
  if (attention.length > 0) out.push("Re-index stale repos");
  out.push("Which repos need attention?");
  const indexed = repos.find((r) => r.current_index_status === "indexed");
  if (indexed) out.push(`How is @${indexed.name} structured?`);
  out.push("Show my conversations");
  out.push("Add a repository");
  return out;
}

function summary(repos: RepoSummary[]): string {
  const attention = repos.filter((r) => needsAttention(r.current_index_status)).length;
  const base = `You have ${repos.length} ${repos.length === 1 ? "repository" : "repositories"} connected.`;
  return attention > 0 ? `${base} ${attention} need${attention === 1 ? "s" : ""} attention.` : base;
}

/** The opening state: one line of context and a few things worth asking. */
export default function Welcome({
  repos,
  error,
  onSuggest,
}: {
  repos: RepoSummary[] | null;
  error: Error | null;
  onSuggest: (prompt: string) => void;
}) {
  const friendly = error ? describeError(error) : null;

  let body: React.ReactNode;
  if (!repos && friendly?.kind === "auth") {
    body = (
      <>
        <p className="text-muted">Sign in to start asking about your code.</p>
        <GitHubButton size="sm" />
      </>
    );
  } else if (!repos && friendly) {
    body = (
      <>
        <p className="text-muted">{friendly.body}</p>
        <p className="text-xs text-faint">Trying again on its own, or say “refresh”.</p>
      </>
    );
  } else if (!repos) {
    body = <span className="skeleton block h-5 w-64 rounded-md" />;
  } else if (repos.length === 0) {
    body = (
      <>
        <p className="text-muted">Install the GitHub App on a repository to get started.</p>
        <InstallAppButton label="Install on GitHub" size="sm" />
      </>
    );
  } else {
    body = (
      <>
        <p className="text-muted">{summary(repos)}</p>
        <div className="flex flex-wrap justify-center gap-2">
          {suggestionsFor(repos).map((s) => (
            <button
              key={s}
              type="button"
              onClick={() => onSuggest(s)}
              className="rounded-full border border-white/10 px-3.5 py-1.5 text-xs text-muted transition-colors
                hover:border-accent/40 hover:text-ink focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent-2"
            >
              {s}
            </button>
          ))}
        </div>
      </>
    );
  }

  return (
    <div className="rise flex flex-col items-center gap-5 pt-[18vh] text-center">
      <h1 className="text-3xl font-semibold tracking-tight sm:text-4xl">
        What do you want to <span className="text-gradient">know</span>?
      </h1>
      {body}
    </div>
  );
}

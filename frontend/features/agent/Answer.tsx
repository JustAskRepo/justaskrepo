import Markdown from "@/components/markdown";
import { blobUrl } from "@/lib/format";
import type { AnswerState } from "@/features/agent/types";
import type { ChatCitation } from "@/types/api";

/**
 * A streamed answer. `[n]` in the text becomes a link to the cited lines on
 * GitHub, and the sources the answer actually cited are listed under it.
 */
export default function Answer({
  text,
  citations,
  state,
  error,
  note,
}: {
  text: string;
  citations: ChatCitation[];
  state: AnswerState;
  error?: string;
  note?: string;
}) {
  const byNumber = new Map(citations.map((c) => [c.number, c]));
  const numbers = [...text.matchAll(/\[(\d{1,3}(?:\s*,\s*\d{1,3})*)\]/g)].flatMap((m) => m[1].split(",").map(Number));
  const cited = [...new Set(numbers)]
    .map((n) => byNumber.get(n))
    .filter((c): c is ChatCitation => c !== undefined)
    .sort((a, b) => a.number - b.number);

  const cite = (n: number) => {
    const c = byNumber.get(n);
    if (!c) return `[${n}]`;
    return (
      <a
        href={blobUrl(c)}
        target="_blank"
        rel="noopener noreferrer"
        title={`${c.repository}: ${c.path} lines ${c.start_line}–${c.end_line}`}
        aria-label={`Source ${n}: ${c.path}, lines ${c.start_line} to ${c.end_line}`}
        className="mx-0.5 inline-flex h-[1.15rem] min-w-[1.15rem] items-center justify-center rounded-md bg-accent/15 px-1
          align-[0.15em] font-mono text-[10px] font-semibold text-accent-2 no-underline hover:bg-accent/30"
      >
        {n}
      </a>
    );
  };

  const settled = state === "done" || state === "failed";
  const searching = citations.length > 0 ? `Reading ${citations.length} matching snippets…` : "Searching the code…";
  const status = settled ? null : (note ?? (state === "waiting" ? searching : null));

  return (
    <div className="flex flex-col gap-3">
      {text !== "" && (
        <div className={state === "streaming" && !note ? "stream-caret" : undefined}>
          <Markdown text={text} cite={cite} />
        </div>
      )}

      {status && (
        <p className="text-sm text-muted" role="status">
          {status}
        </p>
      )}

      {state === "failed" && error && (
        <p role="alert" className="rounded-xl border border-danger/25 bg-danger/[0.06] px-4 py-2.5 text-sm text-danger">
          {error} <span className="text-muted">Say “try again” to have it written again.</span>
        </p>
      )}

      {settled && cited.length > 0 && (
        <details className="group text-xs text-muted">
          <summary className="cursor-pointer select-none list-none text-faint hover:text-muted">
            {cited.length} source{cited.length === 1 ? "" : "s"}
            <span className="ml-1 inline-block transition-transform group-open:rotate-90">›</span>
          </summary>
          <ol className="mt-2 flex flex-col gap-1">
            {cited.map((c) => (
              <li key={c.number} className="flex gap-2">
                <span className="w-5 shrink-0 text-right font-mono text-faint">{c.number}</span>
                <a
                  href={blobUrl(c)}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="min-w-0 truncate font-mono hover:text-ink"
                >
                  {c.path}
                  <span className="text-faint">
                    :{c.start_line}–{c.end_line}
                  </span>
                </a>
              </li>
            ))}
          </ol>
        </details>
      )}
    </div>
  );
}

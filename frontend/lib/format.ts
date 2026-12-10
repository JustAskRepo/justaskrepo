/**
 * Small presentation helpers. Pure, client-safe formatting utilities.
 */

/** Human-readable relative time, e.g. "3 min ago". */
export function timeAgo(iso: string | null): string {
  if (!iso) return "never";
  const then = new Date(iso).getTime();
  const seconds = Math.round((Date.now() - then) / 1000);
  if (seconds < 60) return "just now";
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours} h ago`;
  const days = Math.round(hours / 24);
  return `${days} d ago`;
}

/** Short commit sha, e.g. "a1b2c3d". */
export function shortSha(sha: string | null): string {
  return sha ? sha.slice(0, 7) : "—";
}

/** GitHub link to the exact lines a citation points at, at its commit. */
export function blobUrl(c: {
  repository: string;
  commit_sha: string;
  path: string;
  start_line: number;
  end_line: number;
}): string {
  const path = c.path.split("/").map(encodeURIComponent).join("/");
  const lines = c.start_line === c.end_line ? `L${c.start_line}` : `L${c.start_line}-L${c.end_line}`;
  return `https://github.com/${c.repository}/blob/${c.commit_sha}/${path}#${lines}`;
}

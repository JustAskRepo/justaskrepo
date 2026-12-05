/** How many sent prompts Up can reach back to. */
const LIMIT = 50;

/**
 * Prompts sent this visit, oldest first, and where Up/Down has walked to:
 * `cursor` is an index into `entries`, or `null` while editing a fresh prompt,
 * which is kept in `draft` so walking back past the newest entry restores it.
 */
export interface PromptHistory {
  entries: string[];
  cursor: number | null;
  draft: string;
}

export const EMPTY_HISTORY: PromptHistory = { entries: [], cursor: null, draft: "" };

/** Records a sent prompt; the same prompt twice in a row is kept once. */
export function remember(history: PromptHistory, prompt: string): PromptHistory {
  const entries = history.entries.at(-1) === prompt ? history.entries : [...history.entries, prompt].slice(-LIMIT);
  return { entries, cursor: null, draft: "" };
}

/**
 * One step older (Up) or newer (Down). `value` is what the box holds now,
 * saved as the draft when the walk starts. `null` when there is nowhere to go.
 */
export function step(
  history: PromptHistory,
  direction: "older" | "newer",
  value: string,
): { history: PromptHistory; value: string } | null {
  const { entries, cursor } = history;
  if (direction === "older") {
    const next = cursor === null ? entries.length - 1 : cursor - 1;
    if (next < 0) return null;
    const draft = cursor === null ? value : history.draft;
    return { history: { entries, cursor: next, draft }, value: entries[next] };
  }
  if (cursor === null) return null;
  if (cursor + 1 < entries.length) {
    return { history: { ...history, cursor: cursor + 1 }, value: entries[cursor + 1] };
  }
  return { history: { entries, cursor: null, draft: "" }, value: history.draft };
}

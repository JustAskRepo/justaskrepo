/**
 * How long to wait before retry number `attempt` (counting from 0):
 * exponential and capped, with full jitter, so tabs that failed together do
 * not retry together.
 */
export function backoffDelay(
  attempt: number,
  { baseMs = 1000, capMs = 30_000 }: { baseMs?: number; capMs?: number } = {},
  random: () => number = Math.random,
): number {
  return Math.round(random() * Math.min(capMs, baseMs * 2 ** attempt));
}

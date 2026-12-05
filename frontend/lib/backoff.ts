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

/**
 * Runs `task` until it succeeds, waiting `delay(attempt)` between tries, for as
 * long as `retryable` says a failure may pass. Returns a function that cancels
 * what is left; nothing is reported after it.
 */
export function retrying<T>(
  task: () => Promise<T>,
  {
    onSuccess,
    onFailure,
    retryable,
  }: { onSuccess: (value: T) => void; onFailure: (err: unknown) => void; retryable: (err: unknown) => boolean },
  delay: (attempt: number) => number = (attempt) => backoffDelay(attempt),
): () => void {
  let cancelled = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const attempt = (n: number) => {
    task().then(
      (value) => {
        if (!cancelled) onSuccess(value);
      },
      (err: unknown) => {
        if (cancelled) return;
        onFailure(err);
        if (retryable(err)) timer = setTimeout(() => attempt(n + 1), delay(n));
      },
    );
  };
  attempt(0);
  return () => {
    cancelled = true;
    clearTimeout(timer);
  };
}

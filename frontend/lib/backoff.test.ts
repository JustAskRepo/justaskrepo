import { afterEach, describe, expect, it, vi } from "vitest";
import { backoffDelay, retrying } from "@/lib/backoff";

describe("backoffDelay", () => {
  it("doubles from the base up to the cap", () => {
    const top = () => 1;
    expect([0, 1, 2, 3].map((n) => backoffDelay(n, {}, top))).toEqual([1000, 2000, 4000, 8000]);
    expect(backoffDelay(10, {}, top)).toBe(30_000);
    expect(backoffDelay(2, { baseMs: 100, capMs: 300 }, top)).toBe(300);
  });

  it("scales the ceiling by the jitter", () => {
    expect(backoffDelay(2, {}, () => 0.5)).toBe(2000);
    expect(backoffDelay(2, {}, () => 0)).toBe(0);
  });
});

describe("retrying", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  const outcomes = (...results: (string | Error)[]) => {
    const task = vi.fn(() => {
      const next = results.shift() ?? "late";
      return next instanceof Error ? Promise.reject(next) : Promise.resolve(next);
    });
    return task;
  };

  it("retries after each failure until the task succeeds", async () => {
    vi.useFakeTimers();
    const task = outcomes(new Error("a"), new Error("b"), "done");
    const seen: string[] = [];
    retrying(
      task,
      { onSuccess: (v) => seen.push(`ok:${v}`), onFailure: (e) => seen.push(`fail:${(e as Error).message}`), retryable: () => true },
      (n) => (n + 1) * 100,
    );
    await vi.advanceTimersByTimeAsync(99);
    expect(task).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1 + 200);
    expect(seen).toEqual(["fail:a", "fail:b", "ok:done"]);
    expect(task).toHaveBeenCalledTimes(3);
  });

  it("stops at a failure retrying won't fix, and when cancelled", async () => {
    vi.useFakeTimers();
    const fatal = outcomes(new Error("signed out"), "never");
    retrying(fatal, { onSuccess: () => {}, onFailure: () => {}, retryable: () => false }, () => 10);
    await vi.advanceTimersByTimeAsync(100);
    expect(fatal).toHaveBeenCalledTimes(1);

    const flaky = outcomes(new Error("a"), "done");
    const onSuccess = vi.fn();
    const cancel = retrying(flaky, { onSuccess, onFailure: () => {}, retryable: () => true }, () => 10);
    await vi.advanceTimersByTimeAsync(0);
    cancel();
    await vi.advanceTimersByTimeAsync(100);
    expect(flaky).toHaveBeenCalledTimes(1);
    expect(onSuccess).not.toHaveBeenCalled();
  });
});

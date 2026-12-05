import { describe, expect, it } from "vitest";
import { backoffDelay } from "@/lib/backoff";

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

"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { getRepoStatus, getRepos, isSignedOut } from "@/lib/api-client";
import { backoffDelay, retrying } from "@/lib/backoff";
import { type JobProgress, progressOf, withStatuses } from "@/features/repos/progress";
import { isActive } from "@/features/repos/status";
import type { RepoSummary } from "@/types/api";

/** How often a queued or indexing repository's job is read. */
const PROGRESS_MS = 2000;

export interface ReposState {
  repos: RepoSummary[] | null;
  error: Error | null;
  /** A user-triggered refresh is in flight. */
  refreshing: boolean;
  /** Epoch ms of the last successful load. */
  lastUpdated: number | null;
  /** Forces a GitHub re-read; resolves with the fresh list, or null on failure. */
  refresh: () => Promise<RepoSummary[] | null>;
  /** Re-reads the list as Axum has it, without asking GitHub; same result as `refresh`. */
  reload: () => Promise<RepoSummary[] | null>;
  /** The latest job of each repository read while it was queued or indexing, by id. */
  progress: Record<string, JobProgress>;
}

/**
 * Loads the repo list from Axum in the browser (static export — no server to
 * fetch on). While a repo is queued or indexing, its status is read every two
 * seconds: the job's stage and percentage land in `progress`, and the row in
 * the list turns indexed (or failed) in place when the job ends.
 *
 * A failed poll keeps the last good list and only sets `error`; the dashboard
 * shows a full error screen just when there is nothing to show yet. A failed
 * first load is retried with backoff until it succeeds, unless the visitor is
 * signed out.
 */
export function useRepos(): ReposState {
  const [repos, setRepos] = useState<RepoSummary[] | null>(null);
  const [error, setError] = useState<Error | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [lastUpdated, setLastUpdated] = useState<number | null>(null);
  const [progress, setProgress] = useState<Record<string, JobProgress>>({});
  const alive = useRef(true);

  // State is committed from the promise's callbacks rather than straight-line
  // in the effect body, so mounting never cascades a synchronous re-render.
  const commit = useCallback((data: RepoSummary[]) => {
    if (alive.current) {
      setRepos(data);
      setError(null);
      setLastUpdated(Date.now());
    }
    return data;
  }, []);

  const fail = useCallback((err: unknown) => {
    if (alive.current) {
      setError(err instanceof Error ? err : new Error("Failed to load repositories"));
    }
    return null;
  }, []);

  // `force` separates a button press from a poll: only the former asks Axum to
  // re-read the installation from GitHub instead of serving its throttled view.
  const load = useCallback(
    (force = false) => getRepos({ refresh: force }).then(commit, fail),
    [commit, fail],
  );

  useEffect(() => {
    alive.current = true;
    const cancel = retrying(getRepos, {
      onSuccess: commit,
      onFailure: fail,
      retryable: (err) => !isSignedOut(err),
    });
    return () => {
      alive.current = false;
      cancel();
    };
  }, [commit, fail]);

  // A string, so the poller restarts only when the set of working repos
  // changes, not on every poll that touches the list.
  const working = (repos ?? [])
    .filter((repo) => isActive(repo.current_index_status))
    .map((repo) => repo.repository_id)
    .join(",");

  useEffect(() => {
    if (working === "") return;
    const ids = working.split(",");
    let stopped = false;
    let failures = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      const results = await Promise.allSettled(ids.map((id) => getRepoStatus(id)));
      if (stopped || !alive.current) return;
      const statuses = results.flatMap((r) => (r.status === "fulfilled" ? [r.value] : []));
      if (statuses.length > 0) {
        failures = 0;
        setError(null);
        setRepos((current) => (current ? withStatuses(current, statuses) : current));
        setProgress((current) => ({
          ...current,
          ...Object.fromEntries(statuses.map((s) => [s.repository_id, progressOf(s)])),
        }));
      } else {
        const refused = results.find((r) => r.status === "rejected")?.reason;
        failures += 1;
        fail(refused);
        if (isSignedOut(refused)) return;
      }
      // Polls are chained, not on an interval, so a slow answer never has a
      // second request queued behind it.
      timer = setTimeout(() => void poll(), Math.max(PROGRESS_MS, failures ? backoffDelay(failures) : 0));
    };
    void poll();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [working, fail]);

  const refresh = useCallback(() => {
    setRefreshing(true);
    return load(true).finally(() => {
      if (alive.current) setRefreshing(false);
    });
  }, [load]);

  const reload = useCallback(() => load(), [load]);

  return { repos, error, refreshing, lastUpdated, refresh, reload, progress };
}

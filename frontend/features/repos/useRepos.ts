"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { getRepos, isSignedOut } from "@/lib/api-client";
import { retrying } from "@/lib/backoff";
import { isActive } from "@/features/repos/status";
import type { RepoSummary } from "@/types/api";

/** How often to re-poll while at least one repo is queued or indexing. */
const POLL_MS = 5000;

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
}

/**
 * Loads the repo list from Axum in the browser (static export — no server to
 * fetch on). While any repo is mid-index the list re-polls on its own, so
 * progress lands without the user reaching for reload.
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

  const hasActive = repos?.some((repo) => isActive(repo.current_index_status)) ?? false;

  useEffect(() => {
    if (!hasActive) return;
    const id = setInterval(() => void load(), POLL_MS);
    return () => clearInterval(id);
  }, [hasActive, load]);

  const refresh = useCallback(() => {
    setRefreshing(true);
    return load(true).finally(() => {
      if (alive.current) setRefreshing(false);
    });
  }, [load]);

  const reload = useCallback(() => load(), [load]);

  return { repos, error, refreshing, lastUpdated, refresh, reload };
}

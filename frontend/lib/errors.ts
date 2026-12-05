import { ApiError, NetworkError } from "@/lib/api-client";

/**
 * Turns a thrown error into copy a person can act on. Transport details
 * (`API /repositories failed: 404`) are kept, but demoted to `detail` so the UI
 * can tuck them away behind a disclosure instead of leading with them.
 *
 * Wording stays subject-free so callers can use it for any failed action.
 */
export type ErrorKind =
  | "auth"
  | "forbidden"
  | "offline"
  | "notFound"
  | "rejected"
  | "rateLimit"
  | "unavailable"
  | "server"
  | "unknown";

export interface FriendlyError {
  kind: ErrorKind;
  /** Headline for a full error panel. */
  title: string;
  /** What happened, and what to do about it. */
  body: string;
  /** Short phrase for a one-line inline notice. */
  inline: string;
  /** The original message, for a collapsed "technical details" view. */
  detail: string;
}

/** The server's message as a sentence, without the lead-in its error type adds. */
function sentence(message: string): string {
  const bare = message.replace(/^(validation failed|conflict): /, "");
  const capital = bare.charAt(0).toUpperCase() + bare.slice(1);
  return /[.!?]$/.test(capital) ? capital : `${capital}.`;
}

function waitFor(seconds: number): string {
  if (seconds < 60) return `${seconds} second${seconds === 1 ? "" : "s"}`;
  const minutes = Math.ceil(seconds / 60);
  return `${minutes} minute${minutes === 1 ? "" : "s"}`;
}

export function describeError(error: unknown): FriendlyError {
  const detail = error instanceof Error ? error.message : String(error);
  const of = (kind: ErrorKind, title: string, body: string, inline: string): FriendlyError => ({
    kind,
    title,
    body,
    inline,
    detail,
  });

  if (error instanceof NetworkError) {
    return of(
      "offline",
      "No connection to JustAskRepo",
      "Your browser couldn’t reach the server. Check your internet connection, then try again.",
      "You appear to be offline",
    );
  }

  if (error instanceof ApiError) {
    const said = error.body ? sentence(error.body.message) : null;
    if (error.status === 401) {
      return of(
        "auth",
        "Your session has expired",
        "Sign in with GitHub again to pick up where you left off.",
        "Your session has expired",
      );
    }
    if (error.status === 403) {
      return of(
        "forbidden",
        "The server refused that request",
        "It didn’t look like it came from this page, so nothing changed. Reload the page and try again.",
        "The server refused the request",
      );
    }
    if (error.status === 404) {
      return of(
        "notFound",
        "That isn’t there anymore",
        "It may have been deleted, or you may no longer have access to it.",
        "It isn’t there anymore",
      );
    }
    if (error.status === 409 || error.status === 422) {
      return of(
        "rejected",
        "That couldn’t be done",
        said ?? "It conflicts with how things are right now. Try again in a moment.",
        said ?? "That couldn’t be done",
      );
    }
    if (error.status === 429) {
      const wait = error.retryAfterSecs;
      return of(
        "rateLimit",
        "Too many requests",
        `A lot of requests went out in a short space of time. ${wait ? `Try again in ${waitFor(wait)}.` : "Wait a moment, then try again."}`,
        wait ? `Too many requests — try again in ${waitFor(wait)}` : "Too many requests — give it a moment",
      );
    }
    if (error.status === 503) {
      return of(
        "unavailable",
        "Part of the service is down",
        "Something the app relies on isn’t responding. It is usually back within a minute — try again shortly.",
        "Part of the service is down",
      );
    }
    if (error.status >= 500) {
      return of(
        "server",
        "Something went wrong on our side",
        "The server ran into a problem handling that. It is usually temporary — try again in a moment.",
        "The server ran into a problem",
      );
    }
    if (said) return of("unknown", "That didn’t work", said, said);
  }

  return of(
    "unknown",
    "Something went wrong",
    "Something unexpected got in the way. Try again — if it keeps happening, the technical details below will help track it down.",
    "Something unexpected got in the way",
  );
}

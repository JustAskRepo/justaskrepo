# ADR-012: Prompt Routing by Gemini Function Calling, Acted On by the Client

**Date:** 2026-12-04
**Status:** Accepted
**Deciders:** Arya Sharma

---

## Context

The app has one input box. Everything goes through it: asking about code, listing
repositories, starting an index, installing the App, reopening a past conversation. The
first version read prompts with a keyword parser in the browser (`features/agent/intents.ts`).
That parser broke on ordinary phrasing ("anything out of date?", "check github for new
commits"), and it could not tell a question about code from a request to act.

Three questions had real alternatives: which model reads the prompt, where its decision
runs, and what happens when it is slow.

## Decision

**1. `chat` routes prompts with Gemini function calling.**

`GetPromptIntentQuery` sends the prompt, the user's repositories with their index status,
the focused repository, the user's 15 most recent conversation titles (numbered), and which
conversation is open. Gemini receives one function
declaration per action, with `toolConfig` mode `ANY` (it must call exactly one) and
temperature 0. Small talk and questions about the app go to a `reply` tool, so every
outcome is a tool call.

**2. The tool call is resolved in `chat/domain`, not trusted.**

`resolve()` maps the call to a `PromptIntent`. Repository names are matched against the
list the caller passed in: full name first, then a short name only if it is unique. A
name that matches nothing is dropped, so the model cannot add a repository to act on.
Selections such as "everything stale" are computed from the statuses here, not by the
model. The model sets a selection only when the user asks for a group by state, so a bare
"re-index" means the repositories named, or else the focused one. `index_repositories` takes
a `branch` only when the user names one, with `default` meaning the default branch. The
browser turns `default` into each repository's own default branch. Without a branch, every
index keeps the branch it follows (ADR-010 decision 7). `set_auto_reindex` must
say on or off; without `enabled`, the reply asks which. Conversations are named by their number in the list, so the model can only pick one
of the user's own. "Delete this chat" with no number means the open one. `retry_answer` means the open conversation's last answer, and with none open the reply says so. The local parser matches "try again" only as the whole message, so "try again with the tests" stays a question. `install_app` takes a `repository` when the user names one by link or `owner/name`. The server then answers with GitHub's install link for it, or why GitHub would refuse: the App is private to another account, or no such account exists (ADR-009 decision 7). `sign_out` signs out this session, or with `everywhere`, every session. The browser asks first before signing out everywhere, because that reaches other devices. An unscoped question goes to the focused repository, or else to the only indexed
one, if there is exactly one.

**3. The server decides; the client acts.**

`POST /api/chat/intents` returns the intent and does nothing else. The browser runs it,
using the same code paths as before, including the confirmation step before re-indexing or
deleting a conversation.

**4. Routing is fast or it is skipped.**

The server makes one attempt with a 4-second timeout and no retries. The browser waits
3.5 seconds, then falls back to the local parser. "help" never leaves the browser.

## Rationale

**Function calling over a classification prompt (1).** A declared schema gives a typed
result (an enum filter, an array of names) instead of text to parse, and mode `ANY` rules
out a free-text answer. The model is the chat model, `gemini-3.5-flash-lite`: routing is a
small decision and has to stay well under a second.

**Resolution in the domain (2).** The model sees repository names, and it will sometimes
invent or misspell one. Matching names in code against the user's own verified list means
the worst a bad call can do is pick the wrong action from the user's own options. Status
selections happen here for the same reason: counting is not the model's strength.

**Client-side execution (3).** Every action already has a route that does its own
authorization and rate limiting. If the server executed intents, it would need a second
path to each action and a way to ask for confirmation mid-request. The intent is a plan,
not a command. Routing also stays inside `chat`, which still depends on no other module:
the route assembles repositories and statuses from `installations` and `indexing`, as it
does for retrieval (ADR-011 §1).

**Fail open to the local parser (4).** Routing is a convenience on top of an input that
already worked. Gemini latency varies widely (measured at 0.6–10.8 seconds, with
occasional 503s), so retrying would make a slow prompt slower. Falling back keeps the box
usable when Gemini is down.

## Consequences

- **Positive:** Natural phrasing works, and adding an action means adding a declaration
  and a `resolve` arm.
- **Positive:** No path from model output to a side effect that skips the existing routes.
- **Negative:** Every prompt costs one Gemini call and about half a second before any work
  starts.
- **Negative:** When routing falls back, the same prompt can be read two ways depending
  on how fast Gemini answered.
- **Negative:** Offering conversation titles invites the model to reopen a conversation
  when the user repeats a question. The instruction restricts the conversation tools to
  explicit requests to open or delete.
- **Mitigation:** The fallback parser covers the common phrasings. Routing shares the chat
  rate limit under its own key, so it cannot use up a user's question budget.

## Review Trigger

- Answers become agentic (ADR-011 review trigger): routing and retrieval may merge into
  one tool-calling loop.
- An action that must run server-side without the client (scheduled or webhook-driven)
  needs the intent to be executable as well as returned.
- Routing latency or cost becomes visible enough to warrant a local classifier first.

# ADR-011: Chat Retrieval Composed at the Route, Detached Generation, Uninstall Purge

**Date:** 2026-12-04
**Status:** Accepted
**Deciders:** Arya Sharma

---

## Context

`chat` answers questions about repositories. Each answer runs the same steps: find the
relevant code, ask Gemini to answer from it, stream the answer to the browser, and keep it.
The code lives in `indexing`, access rules in `installations`, and conversations in `chat`.
The streaming transport is already settled: SSE on an ordinary cookie-authenticated `GET`
(ADR-008 §7).

Four questions had real alternatives.

## Decision

**1. Retrieval is composed in the route, not called by `chat`.**

The stream route asks `chat` what to search (`GetReplyContextQuery`), asks
`installations` which of those repositories the user can still read, searches them through
`indexing`'s `SearchCodeQuery`, and passes the matches into `StreamReplyCommand` as plain
`ReplySource` values. `chat` never names `indexing` or `installations`.
`SearchCodeQuery` is new public surface on `indexing`. Like its other queries it does no
authorization: it embeds the text as a retrieval query, filters each repository to its live
generation (ADR-010 §4), and reports repositories with no index as `unindexed` rather than
failing.

The search text is the question, with the previous question prepended for a follow-up.
That rule is also public on its own, as `GetSearchTextQuery { question, earlier_questions }`,
so the retrieval evaluation (`eval/README.md`) measures the text chat really searches by.
Any change to the rule, such as rewriting follow-ups into standalone questions, goes
behind that query and is measured by the same run.

**2. Asking and answering are two requests; generation is detached from both.**

`POST /api/chat/messages` stores the question and an empty `pending` answer and returns at
once with the answer's stream URL. `GET /api/chat/messages/{id}/stream` claims the answer
(`pending` → `streaming`, one row update, so two tabs cannot both generate it), then spawns
the generation. The request only reads from a channel. A client that disconnects does not
cancel the answer: it is stored when it completes.

An answer is `complete` only when Gemini ends it with `STOP`. A stream that ends with
another finish reason (recitation, safety, length) or none at all is stored `failed` with
its partial text, the sources it was given (so its `[n]` markers still link), and a reason
the user can act on.

`POST /api/chat/conversations/{id}/retry` ("try again") resets a failed answer to `pending`,
clearing its text, sources and reason. It also resets one abandoned unfinished. The answer
keeps its id, and the client streams it again like a new one. Retrieval runs again from the
question before it. Only the conversation's last answer can be retried, because a retried
answer in the middle would no longer match the turns written after it. Anything else is a
`409`. A retry counts against the chat rate limit, as asking does.

Messages are ordered by `messages.seq`, an identity column, not by timestamp. The question
and its answer are inserted in one transaction and can share a `created_at`, and the
history read for an answer is "every message before it", which a tie would cut short.

Streaming an answer that is already `complete` or `failed` replays it from the row. An
answer left `pending` or `streaming` for three minutes is presumed abandoned. A new
question fails it, and a stream request may take it over.

**3. Conversations fix their repositories at creation and record the installation each
was read through.**

`conversation_repositories (conversation_id, repository_id, installation_id, full_name)`.
A follow-up searches the same set. Asking about a different set starts a new conversation.

**4. Losing access deletes the conversations that read through it.**

Stored citations hold paths and line numbers, not code. Answers, however, quote code. So a
conversation goes when the access it read through ends (ADR-009 §6):

- **`InstallationRemovedEvent`:** every conversation that read through the installation,
  whoever asked it.
- **`InstallationRepoRemovedEvent`:** every conversation that read that repository through
  that installation.
- **`RepoAccessRevokedEvent`:** that user's conversations about the repository.

`GET /api/chat/conversations/{id}` also returns `404` when any of the conversation's
repositories is no longer visible to the user. This covers an event the in-memory bus lost.

## Rationale

**Composition over a cross-module query (1).** ADR-009 §5 already lets `indexing` call
`installations`' token query from inside a module, so `chat` calling `SearchCodeQuery` was
available. It was declined for three reasons:

- **Authorization stays in one place.** The route must ask `installations` about access on
  every answer anyway, because a conversation can outlive a grant. Once the route holds
  that list, letting it run the search costs nothing.
- **`chat` can be tested without Qdrant or embeddings.** Its input is a list of sources.
- **Retrieval can change without touching `chat`.** Hybrid search, re-ranking, or a second
  index are all swaps in what the route passes in.

**Two requests (2)** because the stream is a `GET` that a client may repeat, and a `GET`
must not create the question. The `POST` is covered by the session layer's Origin check.

**Detached generation (2).** If generation ran inside the request, closing the tab would
leave a half-written answer that every later stream request found `streaming` and could
not finish. Detached, the answer always reaches a final state, and what the user missed
can be read back. The claim is a single conditional `UPDATE`, which is the same
database-decides pattern ADR-010 §2 uses for jobs.

**Fixed repositories (3).** A follow-up ("and where is that called?") only makes sense
against the same code. Letting the set drift mid-conversation would make earlier citations
point into repositories the current question cannot see. Recording `installation_id` is
what makes decision 4 a single indexed query, rather than a call back into
`installations` from an event handler.

**Purge scope follows the fact (4).** An uninstall or a repository leaving the
installation ends everyone's access through it, so everyone's conversations go. One member
losing access says nothing about another member's, so only theirs go.

## Consequences

- **Positive:** `chat` has no dependency on another module and no knowledge of Qdrant or
  embeddings.
- **Positive:** A closed tab never loses an answer or wedges a conversation.
- **Positive:** Access is rechecked on every answer, not only when the conversation
  started.
- **Negative:** The route holds the most orchestration of any route in the crate: three
  modules and a fallback that fails the answer when a search fails.
- **Negative:** Unlike progress, answers are not streamed through Valkey, so a reconnect
  during generation is refused (`409`) rather than resumed mid-answer.
- **Mitigation:** The frontend reads the stream with `fetch`, never reconnects into the
  `409` window, and on a refused or dropped stream reads the conversation until the answer
  settles. An answer still unsettled after the three-minute stale window has lost its
  writer, so the client asks for the stream again, which takes the answer over.

## Review Trigger

- `chat` or `indexing` moves out of the process (ARCHITECTURE.md §10). Decision 1 becomes
  an HTTP call from the route, and decision 2 needs a shared channel (Valkey streams) so
  any instance can serve a reconnect.
- The retrieval evaluation shows follow-ups ranking their answer lower than standalone
  questions on a set large enough to trust (`eval/README.md`). Rewriting follow-ups then
  earns its extra Gemini call before the first token.
- Agentic answers (tool calls that search more than once per answer) arrive. Retrieval
  then has to move inside the generation loop, which revisits decision 1.
- Multi-instance deployment, where the instance holding the channel is not the one a
  reconnect reaches.

# ADR-010: Indexing Jobs in Postgres, Tarball Fetch, Generation-Swapped Vectors

**Date:** 2026-12-04
**Status:** Accepted
**Deciders:** Arya Sharma

---

## Context

`indexing` turns a repository into searchable chunks: fetch the code at a commit, split it
into chunks, embed each chunk with Gemini, store the vectors in Qdrant, and report progress
while it does so. It is the first module whose work is long-running (minutes, not
milliseconds), spends a rate-limited external API, and holds private source code outside
GitHub.

Six questions had real alternatives.

## Decision

**1. Jobs live in Postgres and are claimed with `FOR UPDATE SKIP LOCKED`. Valkey carries
only live progress.**

`index_jobs` is the queue and the history at once. A worker claims the oldest `queued` row
in the same statement that marks it `running`, so two workers cannot take one job and no
second store has to agree with the first. The percentage the UI polls is written to a
Valkey key with a TTL — it changes every few seconds, nobody needs it after the job ends,
and losing it costs a progress bar.

This replaces the README's earlier sketch of a Valkey-backed queue.

**2. One active job per repository, enforced by the database.**

A partial unique index on `index_jobs (repository_id) WHERE status IN ('queued', 'running')`
makes a duplicate request a conflict rather than a second job. `IndexRepoCommand` catches
that conflict and returns the job already in flight with `deduped: true`. Install-time
auto-indexing and a user pressing the button at the same moment therefore produce one job.

**3. Source is fetched as a tarball from the GitHub REST API at a pinned commit.**

The branch head is resolved to a SHA first (`GET /repos/{repo}/commits/{branch}`), then
`GET /repos/{repo}/tarball/{sha}` is downloaded to a temporary file and read one entry at a
time, keeping only indexable files. Nothing is unpacked to disk. The request uses the
installation token from `installations`' `GetInstallationTokenQuery` (ADR-009 §5).

Every job fetches the whole commit, a re-index included. What a re-index saves is
embedding, not downloading (decision 4).

**4. One Qdrant collection, with an index generation per job.**

Every point carries `repository_id` and `job_id` in its payload. `repository_index
.current_job_id` in Postgres names the live generation; retrieval filters on it. A re-index
writes a complete new generation, flips `current_job_id` in one row update, then deletes
the previous generation's points.

A re-index writes every chunk but embeds only the ones that changed:

- **The hash:** each point stores a `content_hash`, SHA-256 over an embedding-scheme
  version, the model, the dimensions and the exact text embedded. That text is the path and
  the chunk, without line numbers; the lines stay in the payload for citations.
- **The lookup:** before embedding, the job reads vectors by hash, once, in pages of 512:
  the live generation's, and the latest failed job's.
- **A failed job keeps its vectors.** They are valid whatever stopped the job, since the
  hash names what was embedded. Only the newest failure's are kept, and the next successful
  job deletes them. A cancelled job's are discarded. A repository larger than one day's
  embedding quota therefore finishes over several days instead of never.
- **The copy:** a chunk whose hash is there gets that vector. The rest are embedded in
  batches of at most 100 inputs and `GEMINI_EMBEDDING_BATCH_TOKENS` estimated tokens
  (default 20,000).
- **Throttling:** a 429 waits as long as Gemini's `RetryInfo` asks, up to 90 s and five
  times. A used-up daily quota fails the job at once with its own reason, rather than
  "didn't respond".
- **The fallback:** with no live generation, or one that cannot be read, every chunk is
  embedded.

`index_jobs.reused_count` records how many vectors a job copied, and the status endpoint
returns it with the chunk count.

**5. Workers run in-process, a fixed number of them, polling.**

`INDEXING_WORKERS` tasks (default 2) are started from `main.rs` and drained like event
listeners. Each polls for work every few seconds when idle. A job whose heartbeat is older
than the stale threshold is returned to `queued` (up to three attempts), which is how a
crash mid-job recovers.

That makes a claim a lease, and every lease is fenced. The `attempts` value a claim
increments is its fencing token: each write a worker makes (stage, heartbeat, commit,
completion, failure) also requires `status = 'running' AND attempts = <its attempt>`, in
the same statement. A worker that went quiet and lost its job to a newer attempt can
therefore no longer change it, and it stops without touching the generation. Only a job
that was cancelled or given up on has its vectors discarded.

- **Heartbeat:** renewed in the background for the whole run, because the download and
  chunking stages have no batch loop to check in from.
- **Retries:** a retry indexes the commit the first attempt resolved. Each attempt deletes
  its job's generation before writing.
- **Point ids:** UUIDv5 over the job, the path and the line span.

Together, these mean anything a lost attempt still writes overwrites the same points with
the same content rather than adding to them.

**6. Staleness is the indexed commit compared with the branch head, which is tracked
three ways.**

`repository_index` records `head_sha` and `head_checked_at` beside the indexed
`commit_sha`. When the two differ, the repository is `stale`: its index still answers, but
from older code. The head is updated by:

- **Push webhooks.** The `webhooks` dispatcher sends `RecordBranchHeadCommand`. It is
  recorded only when the push is to the indexed ref (`HEAD` means the default branch), so a
  push to a feature branch changes nothing.
- **A periodic sweep.** Every minute, a task claims up to 20 repositories whose head was
  last checked more than `INDEXING_HEAD_CHECK_INTERVAL_SECS` ago (default 30 minutes), using
  `FOR UPDATE SKIP LOCKED`, and resolves their ref through the GitHub API.
- **On request.** `GET /api/repositories?refresh=1` checks the user's indexed repositories
  at once (`CheckIndexHeadsCommand`).

A push is a hint, not the truth, because deliveries can be lost or arrive out of order:

- **A push that skips a head:** if its `before` is not the stored head, its head is
  recorded but left unchecked. The sweep takes unchecked heads first and reads the branch
  from GitHub within a minute.
- **Completing a job:** a head recorded while the job ran differs from both the old and the
  new commit. It is newer than either, so completing keeps it. Otherwise the head becomes
  the indexed commit.
- **After every job:** the head is left unchecked for the sweep to confirm. This also catches
  a push that arrived before the repository had an index to record it against.

Staleness is acted on only where someone opted in. `repository_index.auto_reindex` is
off by default and is set per repository with `SetAutoReindexCommand`, through
`PUT /api/repositories/{id}/auto-reindex` or a prompt. Every minute, after the head checks,
the sweep compares each opted-in index with its branch. It queues a job, through the same
one-active-job rule a person's request goes through, as soon as either of these holds:

- **The branch is quiet:** it has not moved for `INDEXING_AUTO_REINDEX_QUIET_SECS`
  (default 300), counted from `head_moved_at`. A burst of pushes becomes one job.
- **The longest wait is up:** the index has been behind for
  `INDEXING_AUTO_REINDEX_MAX_WAIT_SECS` (default 3600), counted from `stale_since`. A
  branch that is never quiet is still indexed.

Two rules keep it from looping:

- **An unverified head is never acted on.** A push that skips a head, and every completed
  job, leave the head unchecked until the sweep has read it from GitHub.
- **A head a job failed on waits for a new one.** If the latest job failed and the branch
  has not moved since that job was queued, nothing is queued.

The job reads the branch when it runs, so it indexes the newest commit rather than the
one that set it off.

**7. A repository has one index, on a branch the user chooses.**

`IndexRepoCommand.branch` is a `BranchChoice`:

- **`Current`:** the branch the live index follows, or the default branch when there is no
  index. This is what a bare "re-index" and `POST …/index` with no body mean, so
  re-indexing never moves an index off the branch someone chose.
- **`Default`:** stored as `HEAD` and resolved when each job runs, so the index follows the
  default branch through a rename. The route turns the default branch's own name into this.
- **`Named(branch)`:** must pass git's ref-name rules, and must not contain `#` or `%`,
  because it goes into a GitHub URL path. It is also checked with GitHub before the job is
  queued. A branch GitHub doesn't have is a `422` that says so.

Indexing another branch replaces the index, as any re-index does. Head tracking, staleness
and automatic re-indexing then follow the new branch (decision 6). If the branch is deleted
before a job runs, the job fails with a reason that says the branch is gone.

## Rationale

**One index per repository (7).** An index per branch would multiply storage and quota
for a question nobody here has asked, which is comparing branches. One switchable index
keeps the model unchanged: one row, one generation, one head. Switching costs little,
because embeddings are reused by content (decision 4), and two branches share most of
their code. The existence check is a GitHub request made only when a branch is named.
Without it, a typo would queue a job that fails, and the repository would show `failed`
while its old index still answered.

**Postgres over Valkey for the queue (1).** A job has a status the UI reads, a history the
user may ask about, and a uniqueness rule. A Valkey list would hold the queue while
Postgres still held the status, and every transition would be a dual write that can
half-succeed — a job popped from the list whose row still says `queued` forever. With one
store, claiming and marking are one statement. Postgres already handles our write volume
(a handful of jobs per install), and `SKIP LOCKED` is the standard shape for exactly this.

**Database-enforced dedupe (2)** because the two triggers race by design: the
`installation.created` webhook and the user landing on the dashboard after installing
arrive within seconds of each other. A check-then-insert in application code loses that
race; a unique index cannot.

**Tarball over `git clone` (3).**

| | `git clone --depth 1` | Tarball API |
| --- | --- | --- |
| Runtime dependency | a `git` binary in the image, and its auth helpers | none — one HTTPS request |
| Credential handling | token in a remote URL or a credential helper, both easy to leak into logs or `.git/config` | `Authorization` header, same as every other GitHub call |
| What lands on disk | working tree plus `.git` | working tree only |
| Pinning | clone a branch, then read its SHA — two moments that can disagree | the SHA is resolved first and the archive is that exact commit |

Re-indexing doesn't diff commits either, though the compare API would make that possible.
The compare API lists at most 300 changed files. An index kept current by applying diffs
is also only as right as the events it saw: one missed push and it drifts for good.
Comparing content hashes with the live generation (decision 4) is right whatever happened
in between, at the cost of downloading the whole commit again.

**Generations over delete-then-write (4).** Deleting a repository's points before writing
new ones leaves a window — the whole length of the job — in which questions about that
repository find nothing. A failed job would leave it empty for good. With generations a
re-index is invisible until it completes, and a failed one changes nothing.

One collection rather than one per repository, because Qdrant's guidance for many small
tenants is a shared collection with a payload index, and per-repository collections would
make collection management part of every install and uninstall.

**Copying vectors by content hash (4)** is how incremental indexers usually avoid repeat
work; LangChain's indexing API, for one, skips documents whose hash it has seen. Embedding
is the slow, rate-limited, paid step, and fetching and chunking are not. Copying into a new
generation, rather than patching the live one in place, keeps the guarantees above: a
re-index is still invisible until it completes, and a failed one changes nothing.

- **Line numbers stay out of the hash** so an edit near the top of a file leaves the
  chunks below it reusable.
- **The lookup happens once per job, not per batch.** Per-batch lookups would split the
  misses across more Gemini requests.
- **Batches are bounded by tokens as well as count.** Gemini limits tokens a minute by
  tier, 30k on the free tier. One hundred 4,000-character chunks are about 100k tokens, and
  a request over the limit is refused on every retry, so count alone can fail a job that
  any amount of waiting would not fix.

**In-process workers (5)** because there is one binary (ARCHITECTURE.md §1.1) and the
extraction path in §10 already names `indexing` as the first module to move out. When it
does, these tasks become a separate process reading the same table — the queue needs no
redesign, which is the other half of the argument for decision 1.

**Fenced leases (5)** because a heartbeat timeout cannot tell a crashed worker from a slow
one. Without a fence, the slow worker carries on beside its replacement. Both write into one
generation, and whichever stops first deletes the other's points as it cleans up. The
standard answer is a fencing token that the storage itself checks, not the worker:

- **Postgres** checks it in each write's `WHERE` clause.
- **Qdrant** cannot check a token, so its writes are made idempotent instead: deterministic
  ids and a pinned commit.

Background renewal is safe because every request the indexing client makes has a timeout,
so a job that keeps renewing is one that is still working.

**Three head sources (6)** because each one covers a gap in the others. Webhooks are
immediate but cannot reach a developer's machine, and a delivery can be lost. The sweep
needs no webhook and bounds how out of date the head can be, at one API call per
repository per interval. A refresh lets the user who has just pushed see the change
without waiting. Recording the head, rather than queueing a job on every push, keeps
embedding cost under the user's control: a busy repository would otherwise re-embed on
every commit.

**Opt-in, reconciled re-indexing (6).** The sweep compares where each branch is with
what is indexed on every tick, the way a Kubernetes controller reconciles, instead of
starting a job from each webhook. A lost delivery, a push during a job, or a restart is
therefore caught up on the next tick without a special case. A quiet window plus a
longest wait is the usual debounce pair. A retry is keyed to the branch moving, not to a
timer, because the same commit fails the same way and a cooldown only slows the loop. It
stays opt-in because it spends the user's quota without asking. Decision 4 makes each job
cost only what changed, but that is still a cost the user should choose.

## Consequences

- **Positive:** A job is never lost between two stores; the table answers "what happened to
  my index" on its own.
- **Positive:** Re-indexing never makes a repository temporarily unanswerable.
- **Positive:** No `git` binary in the image and no token in a URL.
- **Positive:** A job re-queued after a stall can be neither duplicated nor wiped by the
  attempt it replaced.
- **Positive:** Re-indexing an unchanged repository makes no embedding calls, and an edit
  re-embeds only the chunks it touched.
- **Negative:** A job holds the live generation's vectors in memory while it runs, and a
  failed job's too. Merged by hash, that is about 46 MB at the 15,000-chunk limit with 768
  dimensions (15,000 × 768 × 4 bytes) when the two mostly overlap, and up to twice that when
  they don't. It grows with either setting.
- **Negative:** A repository that keeps failing keeps one partial generation in Qdrant until
  a job succeeds.
- **Negative:** Qdrant normalises vectors in a cosine collection, so a copied vector is the
  normalised form of the one Gemini returned. Cosine search ranks them the same.
- **Negative:** Changing the model, the dimensions or the shape of the embedded text makes
  every hash miss, so the next index of each repository embeds everything again.
- **Mitigation:** `EMBEDDING_SCHEME` must be bumped when the embedded text changes shape. A
  test pins one hash and fails until it is.
- **Negative:** A retry indexes the commit chosen when the job first ran, which may be
  behind the branch by then. Head tracking reports the result as stale.
- **Negative:** Polling adds up to one poll interval of latency between enqueue and start.
- **Negative:** Old generations whose cleanup fails leave orphaned points in Qdrant. They
  are invisible to retrieval (it filters on the current generation) but still cost storage.
- **Negative:** Private source code now lives, as chunk text, in Qdrant. Losing access must
  remove it:
  - `InstallationRemovedEvent` purges every repository indexed through that installation.
  - `InstallationRepoRemovedEvent` purges a repository that left its installation.
- **Mitigation:** Cleanup is retried by the next successful job for the same repository,
  which deletes every generation that is not current rather than only the one before it.

- **Negative:** Freshness needs the App subscribed to `push` events. Without that, the
  sweep alone limits detection to one interval.
- **Positive:** An opted-in index catches up within the quiet window, plus up to a minute,
  of the last push. It recovers from lost deliveries on its own.
- **Negative:** An automatic job that fails is not retried until the branch moves again.
  Until then, or until someone re-indexes, the repository shows `failed`.

## Review Trigger

- `indexing` moves out of the main process (ARCHITECTURE.md §10).
- Job volume makes polling a visible delay, or Postgres a contention point.
- Repositories big enough that downloading the whole commit dominates a re-index, which
  would make fetching only changed files worth the drift risk (decision 3).
- Holding a generation's vectors in memory becomes a problem, through a much higher
  `INDEXING_MAX_CHUNKS` or dimension count. Looking hashes up per batch trades that memory
  for more Gemini requests.
- Retrieval quality needs more than one vector per chunk (hybrid search), which revisits
  the payload shape in decision 4.
- Automatic re-indexing is wanted by default, or for branches other than the one indexed
  (decision 6).
- Someone wants answers from two branches of one repository at once, which needs an index
  per branch rather than one switchable index (decision 7).
- The one-minute sweep becomes a noticeable delay after the quiet window ends.

-- `indexing` owns both tables (ADR-010). Neither references another module's
-- tables: repository and installation ids are GitHub's, copied in, so this
-- module never joins across a boundary and survives extraction unchanged.

-- The queue and the history in one table. A worker claims the oldest queued
-- row with FOR UPDATE SKIP LOCKED in the same statement that marks it running
-- (ADR-010 decision 1).
CREATE TABLE index_jobs (
    id              UUID        PRIMARY KEY,
    repository_id   BIGINT      NOT NULL,
    -- The grant whose token reads the repository, and the key uninstall
    -- purges by.
    installation_id BIGINT      NOT NULL,
    full_name       TEXT        NOT NULL,
    -- A branch name, or HEAD for the default branch. Resolved to commit_sha
    -- before anything is fetched, so the job indexes exactly one commit.
    git_ref         TEXT        NOT NULL,
    commit_sha      TEXT,
    status          TEXT        NOT NULL
        CHECK (status IN ('queued', 'running', 'succeeded', 'failed', 'cancelled', 'superseded')),
    stage           TEXT
        CHECK (stage IN ('cloning', 'chunking', 'embedding', 'storing')),
    attempts        INTEGER     NOT NULL DEFAULT 0,
    -- User-facing reason, never a raw upstream error.
    error           TEXT,
    -- NULL when the job came from an install rather than a person.
    requested_by    BIGINT,
    chunk_count     INTEGER,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    started_at      TIMESTAMPTZ,
    heartbeat_at    TIMESTAMPTZ,
    finished_at     TIMESTAMPTZ
);

-- One active job per repository. A duplicate request is a conflict, not a
-- second job (ADR-010 decision 2).
CREATE UNIQUE INDEX index_jobs_one_active_per_repository
    ON index_jobs (repository_id)
    WHERE status IN ('queued', 'running');

CREATE INDEX index_jobs_queued_idx
    ON index_jobs (created_at)
    WHERE status = 'queued';

CREATE INDEX index_jobs_repository_created_idx
    ON index_jobs (repository_id, created_at DESC);

-- The live index for a repository. current_job_id names the Qdrant generation
-- retrieval filters on; flipping it is how a re-index goes live atomically
-- (ADR-010 decision 4).
CREATE TABLE repository_index (
    repository_id   BIGINT      PRIMARY KEY,
    installation_id BIGINT      NOT NULL,
    current_job_id  UUID        NOT NULL REFERENCES index_jobs(id),
    commit_sha      TEXT        NOT NULL,
    chunk_count     INTEGER     NOT NULL,
    indexed_at      TIMESTAMPTZ NOT NULL
);

CREATE INDEX repository_index_installation_id_idx
    ON repository_index (installation_id);

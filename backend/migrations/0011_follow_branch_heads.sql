-- Opt-in automatic re-indexing (ADR-010 decision 6). A live index follows its
-- branch only when someone turned this on; otherwise staleness is only shown.
ALTER TABLE repository_index
    ADD COLUMN auto_reindex BOOLEAN NOT NULL DEFAULT false,
    -- When head_sha last changed. The quiet window counts from here, so a burst
    -- of pushes is indexed once, after the last of them.
    ADD COLUMN head_moved_at TIMESTAMPTZ,
    -- When the live index fell behind its branch. The longest wait counts from
    -- here, so a branch that never goes quiet is still indexed.
    ADD COLUMN stale_since TIMESTAMPTZ;

UPDATE repository_index
SET head_moved_at = now(), stale_since = now()
WHERE head_sha IS NOT NULL AND head_sha <> commit_sha;

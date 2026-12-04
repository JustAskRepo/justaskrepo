-- Where the indexed branch is now, so an index that has fallen behind can be
-- told apart from a current one (ADR-010 decision 6). NULL until first known.
ALTER TABLE repository_index
    ADD COLUMN head_sha        TEXT,
    ADD COLUMN head_checked_at TIMESTAMPTZ;

-- Every index built from here on starts level with its branch.
UPDATE repository_index SET head_sha = commit_sha, head_checked_at = indexed_at;

CREATE INDEX repository_index_head_checked_at_idx
    ON repository_index (head_checked_at NULLS FIRST);

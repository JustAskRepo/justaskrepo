-- Nothing ever marked a job superseded: a newer job is refused while one is
-- active, and a cancelled job is `cancelled`. A status no code writes is one
-- every reader still has to handle.
ALTER TABLE index_jobs DROP CONSTRAINT index_jobs_status_check;
ALTER TABLE index_jobs ADD CONSTRAINT index_jobs_status_check
    CHECK (status IN ('queued', 'running', 'succeeded', 'failed', 'cancelled'));

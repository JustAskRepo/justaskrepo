-- How many of a finished job's chunks were copied from the index it replaced
-- instead of being embedded again (ADR-010 decision 3). NULL until a job
-- succeeds, and for jobs that succeeded before reuse was counted.
ALTER TABLE index_jobs ADD COLUMN reused_count INTEGER;

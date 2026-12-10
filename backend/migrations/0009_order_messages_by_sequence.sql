-- Messages are ordered by a sequence, not by when they were written. A
-- question and its answer are written together, and clock_timestamp() can give
-- both the same value, which dropped the question from its own answer's
-- context. Existing rows are numbered in the order they were read until now.
ALTER TABLE messages ADD COLUMN seq BIGINT;

UPDATE messages m
SET seq = ordered.n
FROM (
    SELECT id, row_number() OVER (ORDER BY created_at, role DESC, id) AS n
    FROM messages
) ordered
WHERE m.id = ordered.id;

ALTER TABLE messages ALTER COLUMN seq SET NOT NULL;
ALTER TABLE messages ALTER COLUMN seq ADD GENERATED ALWAYS AS IDENTITY;

SELECT setval(
    pg_get_serial_sequence('messages', 'seq'),
    COALESCE((SELECT max(seq) FROM messages), 0) + 1,
    false
);

CREATE INDEX messages_conversation_id_seq_idx ON messages (conversation_id, seq);
DROP INDEX messages_conversation_id_created_at_idx;

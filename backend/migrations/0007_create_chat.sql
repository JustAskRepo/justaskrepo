-- Conversations and their messages (ADR-011). Owned by the `chat` module.

CREATE TABLE conversations (
    id         UUID        PRIMARY KEY,
    user_id    BIGINT      NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    title      TEXT        NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX conversations_user_id_updated_at_idx
    ON conversations (user_id, updated_at DESC);

-- The repositories a conversation asks about, fixed when it starts. The
-- installation each was read through is kept so an uninstall can find and
-- delete the conversations that quote its code.
CREATE TABLE conversation_repositories (
    conversation_id UUID   NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    repository_id   BIGINT NOT NULL,
    installation_id BIGINT NOT NULL,
    full_name       TEXT   NOT NULL,
    PRIMARY KEY (conversation_id, repository_id)
);

CREATE INDEX conversation_repositories_installation_id_idx
    ON conversation_repositories (installation_id);

CREATE TABLE messages (
    id              UUID        PRIMARY KEY,
    conversation_id UUID        NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    role            TEXT        NOT NULL CHECK (role IN ('user', 'assistant')),
    content         TEXT        NOT NULL DEFAULT '',
    status          TEXT        NOT NULL
                    CHECK (status IN ('pending', 'streaming', 'complete', 'failed')),
    citations       JSONB       NOT NULL DEFAULT '[]'::jsonb,
    error           TEXT,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);

CREATE INDEX messages_conversation_id_created_at_idx
    ON messages (conversation_id, created_at);

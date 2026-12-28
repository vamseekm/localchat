CREATE TABLE IF NOT EXISTS attachments (
    id TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NULL REFERENCES conversations(id),
    message_id BIGINT NULL REFERENCES messages(id),
    position INTEGER NOT NULL DEFAULT 0,
    filename TEXT NOT NULL,
    kind TEXT NOT NULL,
    media_type TEXT NOT NULL,
    size_bytes BIGINT NOT NULL,
    extracted_chars BIGINT NOT NULL,
    content_text TEXT NOT NULL,
    page_count INTEGER NULL,
    truncated INTEGER NOT NULL DEFAULT 0,
    created_at BIGINT NOT NULL,
    deleted_at BIGINT NULL
);

CREATE INDEX IF NOT EXISTS idx_attachments_active_message
    ON attachments (message_id, position, id)
    WHERE deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_attachments_active_conversation
    ON attachments (conversation_id, message_id, position)
    WHERE deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_attachments_active_staged_created
    ON attachments (created_at)
    WHERE deleted_at IS NULL AND message_id IS NULL;

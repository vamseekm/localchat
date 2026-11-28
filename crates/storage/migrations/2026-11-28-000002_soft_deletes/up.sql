ALTER TABLE conversations ADD COLUMN deleted_at BIGINT NULL;
ALTER TABLE messages ADD COLUMN deleted_at BIGINT NULL;

CREATE INDEX IF NOT EXISTS idx_conversations_active_updated_at
    ON conversations(updated_at DESC)
    WHERE deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_messages_active_conversation_id
    ON messages(conversation_id, id)
    WHERE deleted_at IS NULL;

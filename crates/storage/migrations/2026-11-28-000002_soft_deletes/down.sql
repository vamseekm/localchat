DROP INDEX IF EXISTS idx_messages_active_conversation_id;
DROP INDEX IF EXISTS idx_conversations_active_updated_at;
ALTER TABLE messages DROP COLUMN deleted_at;
ALTER TABLE conversations DROP COLUMN deleted_at;

CREATE TABLE IF NOT EXISTS prompt_presets (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    prompt TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    deleted_at BIGINT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_prompt_presets_active_name_unique
    ON prompt_presets(name COLLATE NOCASE)
    WHERE deleted_at IS NULL;

ALTER TABLE conversations ADD COLUMN system_prompt TEXT NULL;
ALTER TABLE conversations ADD COLUMN prompt_preset_id TEXT NULL REFERENCES prompt_presets(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_conversations_active_prompt_preset_id
    ON conversations(prompt_preset_id)
    WHERE deleted_at IS NULL AND prompt_preset_id IS NOT NULL;

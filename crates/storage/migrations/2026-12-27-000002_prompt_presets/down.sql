DROP INDEX IF EXISTS idx_conversations_active_prompt_preset_id;
DROP INDEX IF EXISTS idx_prompt_presets_active_name_unique;
ALTER TABLE conversations DROP COLUMN prompt_preset_id;
ALTER TABLE conversations DROP COLUMN system_prompt;
DROP TABLE IF EXISTS prompt_presets;

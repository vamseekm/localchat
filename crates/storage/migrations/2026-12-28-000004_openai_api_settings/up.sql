ALTER TABLE settings ADD COLUMN openai_api_enabled INTEGER NOT NULL DEFAULT 0;
ALTER TABLE settings ADD COLUMN openai_api_require_key INTEGER NOT NULL DEFAULT 0;
ALTER TABLE settings ADD COLUMN openai_api_key TEXT;

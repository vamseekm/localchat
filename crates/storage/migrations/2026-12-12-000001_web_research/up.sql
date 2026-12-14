ALTER TABLE settings ADD COLUMN enable_web_search INTEGER NOT NULL DEFAULT 1;
ALTER TABLE messages ADD COLUMN sources_json TEXT;

CREATE TABLE IF NOT EXISTS local_weights (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    quantization TEXT NOT NULL,
    entry_path TEXT NOT NULL,
    files_json TEXT NOT NULL,
    size_bytes BIGINT NOT NULL,
    active_label TEXT NOT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    deleted_at BIGINT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_local_weights_active_path
    ON local_weights (entry_path)
    WHERE deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_local_weights_active_created
    ON local_weights (created_at)
    WHERE deleted_at IS NULL;

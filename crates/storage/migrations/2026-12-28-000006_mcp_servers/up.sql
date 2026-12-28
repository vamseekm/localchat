CREATE TABLE IF NOT EXISTS mcp_servers (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    command TEXT NOT NULL,
    args_json TEXT NOT NULL,
    cwd TEXT NULL,
    env_json TEXT NOT NULL,
    timeout_secs INTEGER NOT NULL DEFAULT 30,
    enabled INTEGER NOT NULL DEFAULT 1,
    cached_tools_json TEXT NULL,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    deleted_at BIGINT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_mcp_servers_active_name
    ON mcp_servers(name COLLATE NOCASE)
    WHERE deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_mcp_servers_active_order
    ON mcp_servers(created_at, id)
    WHERE deleted_at IS NULL;

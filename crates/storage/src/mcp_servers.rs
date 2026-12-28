//! Async Diesel queries and updates for the `mcp_servers` table.
//!
//! All deletions are transactional soft deletes that stamp `deleted_at` and wipe stored
//! environment secrets (`env_json = "{}"`).

use std::collections::BTreeMap;
use std::fmt;

use diesel::prelude::*;
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use diesel_async::{AsyncConnection, RunQueryDsl};
use garde::Validate;
use protocol::{
    CreateMcpServerRequest, MCP_DEFAULT_TIMEOUT_SECS, MCP_MAX_SERVERS, McpEnvPatch, McpToolInfo,
    UpdateMcpServerRequest,
};
use uuid::Uuid;

use crate::{
    db::now_millis,
    error::StorageError,
    models::{McpServerRow, NewMcpServerRow},
    schema::mcp_servers,
    store::Storage,
};

/// Internal persisted MCP server configuration loaded from SQLite, including secret environment
/// values needed by the local stdio runtime.
///
/// Intentionally does not implement `serde::Serialize` and redacts `env` values in [`fmt::Debug`]
/// so raw secrets cannot accidentally leak into HTTP responses or logs.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredMcpServer {
    pub id: String,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
    pub timeout_secs: u32,
    pub enabled: bool,
    pub cached_tools: Option<Vec<McpToolInfo>>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl fmt::Debug for StoredMcpServer {
    /// Formats server metadata while printing only environment keys (never values).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let env_keys: Vec<&str> = self.env.keys().map(String::as_str).collect();
        f.debug_struct("StoredMcpServer")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("env_keys", &env_keys)
            .field("timeout_secs", &self.timeout_secs)
            .field("enabled", &self.enabled)
            .field(
                "cached_tools_count",
                &self.cached_tools.as_ref().map(Vec::len),
            )
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

impl Storage {
    /// Lists all active (non-deleted) MCP servers ordered case-insensitively by `name` and then
    /// by `created_at` ascending.
    ///
    /// # Errors
    /// Returns [`StorageError::Internal`] if querying or deserializing SQLite rows fails.
    pub async fn list_mcp_servers(&self) -> Result<Vec<StoredMcpServer>, StorageError> {
        let mut conn = self.conn.lock().await;
        let rows = mcp_servers::table
            .filter(mcp_servers::deleted_at.is_null())
            .select(McpServerRow::as_select())
            .order((
                diesel::dsl::sql::<diesel::sql_types::Text>("name COLLATE NOCASE").asc(),
                mcp_servers::created_at.asc(),
            ))
            .load(&mut *conn)
            .await
            .map_err(StorageError::db_err("failed to list MCP servers"))?;

        rows.into_iter().map(StoredMcpServer::try_from).collect()
    }

    /// Loads one active (non-deleted) MCP server by `id`.
    ///
    /// # Errors
    /// Returns [`StorageError::NotFound`] if `id` does not exist or is soft-deleted, or
    /// [`StorageError::Internal`] on SQLite or deserialization failure.
    pub async fn get_mcp_server(&self, id: &str) -> Result<StoredMcpServer, StorageError> {
        let mut conn = self.conn.lock().await;
        let row = mcp_servers::table
            .filter(mcp_servers::id.eq(id))
            .filter(mcp_servers::deleted_at.is_null())
            .select(McpServerRow::as_select())
            .first(&mut *conn)
            .await
            .optional()
            .map_err(StorageError::db_err("failed to load MCP server"))?
            .ok_or_else(|| StorageError::mcp_server_not_found(id))?;

        StoredMcpServer::try_from(row)
    }

    /// Validates and inserts a new active MCP server, enforcing the [`MCP_MAX_SERVERS`] active cap
    /// and case-insensitive unique active names.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `garde` validation rejects `req` or the active
    /// server cap is reached, [`StorageError::Conflict`] if an active server with the same
    /// case-insensitive name already exists, or [`StorageError::Internal`] on SQLite failure.
    pub async fn create_mcp_server(
        &self,
        req: CreateMcpServerRequest,
    ) -> Result<StoredMcpServer, StorageError> {
        // Phase 1: Validate inbound DTO fields and normalize persisted values.
        req.validate()
            .map_err(|report| StorageError::InvalidInput(report.to_string()))?;
        let name = req.name.trim().to_string();
        let command = req.command.trim().to_string();
        let args = req.args;
        let cwd = req.cwd.map(|path| path.trim().to_string());
        let env = build_created_env(req.env)?;
        let timeout_secs = req.timeout_secs;
        let enabled = req.enabled;
        let id = format!("mcp--{}", Uuid::new_v4());

        let args_json = serde_json::to_string(&args)
            .map_err(StorageError::db_err("failed to serialize MCP arguments"))?;
        let env_json = serde_json::to_string(&env)
            .map_err(StorageError::db_err("failed to serialize MCP environment"))?;
        let timeout_i32 = i32::try_from(timeout_secs)
            .map_err(|_| StorageError::InvalidInput("timeout_secs out of range".to_string()))?;

        // Phase 2: Enforce active server cap and insert atomically inside one transaction.
        let mut conn = self.conn.lock().await;
        conn.transaction(async |tx| {
            let active_count: i64 = mcp_servers::table
                .filter(mcp_servers::deleted_at.is_null())
                .count()
                .get_result(tx)
                .await
                .map_err(StorageError::db_err("failed to count MCP servers"))?;
            if usize::try_from(active_count).unwrap_or(usize::MAX) >= MCP_MAX_SERVERS {
                return Err(StorageError::InvalidInput(format!(
                    "at most {MCP_MAX_SERVERS} MCP servers may be configured"
                )));
            }

            let now = now_millis();
            let new_row = NewMcpServerRow {
                id: &id,
                name: &name,
                command: &command,
                args_json: &args_json,
                cwd: cwd.as_deref(),
                env_json: &env_json,
                timeout_secs: timeout_i32,
                enabled,
                cached_tools_json: None,
                created_at: now,
                updated_at: now,
            };
            diesel::insert_into(mcp_servers::table)
                .values(&new_row)
                .execute(tx)
                .await
                .map_err(map_mcp_write_error(&name, "failed to create MCP server"))?;

            Ok(StoredMcpServer {
                id,
                name,
                command,
                args,
                cwd,
                env,
                timeout_secs,
                enabled,
                cached_tools: None,
                created_at: now,
                updated_at: now,
            })
        })
        .await
    }

    /// Validates and applies a partial update to active MCP server `id`, preserving existing
    /// environment values when a patch entry supplies `value: None`, and clearing cached tool
    /// metadata whenever `command`, `args`, `cwd`, or `env` changes.
    ///
    /// # Errors
    /// Returns [`StorageError::InvalidInput`] if `req` fails validation, omits all fields, or asks
    /// to preserve an environment key that does not exist; [`StorageError::NotFound`] if `id` is
    /// missing or soft-deleted; [`StorageError::Conflict`] on case-insensitive name collision; or
    /// [`StorageError::Internal`] on SQLite failure.
    pub async fn update_mcp_server(
        &self,
        id: &str,
        req: UpdateMcpServerRequest,
    ) -> Result<StoredMcpServer, StorageError> {
        // Phase 1: Validate inbound DTO fields and reject empty patches before opening a transaction.
        req.validate()
            .map_err(|report| StorageError::InvalidInput(report.to_string()))?;
        if req.name.is_none()
            && req.command.is_none()
            && req.args.is_none()
            && req.cwd.is_none()
            && req.env.is_none()
            && req.timeout_secs.is_none()
            && req.enabled.is_none()
        {
            return Err(StorageError::InvalidInput(
                "MCP server update must include at least one field".to_string(),
            ));
        }

        // Phase 2: Load current active row, merge fields, invalidate cached tools when process
        // config changed, and persist atomically.
        let mut conn = self.conn.lock().await;
        conn.transaction(async |tx| {
            let row = mcp_servers::table
                .filter(mcp_servers::id.eq(id))
                .filter(mcp_servers::deleted_at.is_null())
                .select(McpServerRow::as_select())
                .first(tx)
                .await
                .optional()
                .map_err(StorageError::db_err("failed to load MCP server"))?
                .ok_or_else(|| StorageError::mcp_server_not_found(id))?;
            let current = StoredMcpServer::try_from(row)?;

            let next_name = req
                .name
                .map(|name| name.trim().to_string())
                .unwrap_or(current.name);
            let next_command = req
                .command
                .map(|command| command.trim().to_string())
                .unwrap_or_else(|| current.command.clone());
            let next_args = req.args.unwrap_or_else(|| current.args.clone());
            let next_cwd = match req.cwd {
                None => current.cwd.clone(),
                Some(None) => None,
                Some(Some(path)) => Some(path.trim().to_string()),
            };
            let next_env = match req.env {
                None => current.env.clone(),
                Some(patches) => merge_env_patches(&current.env, patches)?,
            };
            let next_timeout = req.timeout_secs.unwrap_or(current.timeout_secs);
            let next_enabled = req.enabled.unwrap_or(current.enabled);

            let config_changed = next_command != current.command
                || next_args != current.args
                || next_cwd != current.cwd
                || next_env != current.env;
            let next_cached_tools = if config_changed {
                None
            } else {
                current.cached_tools
            };

            let args_json = serde_json::to_string(&next_args)
                .map_err(StorageError::db_err("failed to serialize MCP arguments"))?;
            let env_json = serde_json::to_string(&next_env)
                .map_err(StorageError::db_err("failed to serialize MCP environment"))?;
            let cached_tools_json = next_cached_tools
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(StorageError::db_err("failed to serialize cached MCP tools"))?;
            let timeout_i32 = i32::try_from(next_timeout)
                .map_err(|_| StorageError::InvalidInput("timeout_secs out of range".to_string()))?;
            let now = now_millis();

            diesel::update(
                mcp_servers::table
                    .filter(mcp_servers::id.eq(id))
                    .filter(mcp_servers::deleted_at.is_null()),
            )
            .set((
                mcp_servers::name.eq(&next_name),
                mcp_servers::command.eq(&next_command),
                mcp_servers::args_json.eq(&args_json),
                mcp_servers::cwd.eq(next_cwd.as_deref()),
                mcp_servers::env_json.eq(&env_json),
                mcp_servers::timeout_secs.eq(timeout_i32),
                mcp_servers::enabled.eq(next_enabled),
                mcp_servers::cached_tools_json.eq(cached_tools_json.as_deref()),
                mcp_servers::updated_at.eq(now),
            ))
            .execute(tx)
            .await
            .map_err(map_mcp_write_error(
                &next_name,
                "failed to update MCP server",
            ))?;

            Ok(StoredMcpServer {
                id: current.id,
                name: next_name,
                command: next_command,
                args: next_args,
                cwd: next_cwd,
                env: next_env,
                timeout_secs: next_timeout,
                enabled: next_enabled,
                cached_tools: next_cached_tools,
                created_at: current.created_at,
                updated_at: now,
            })
        })
        .await
    }

    /// Persists the discovered `tools` snapshot for active MCP server `id` and returns the updated
    /// [`StoredMcpServer`].
    ///
    /// # Errors
    /// Returns [`StorageError::NotFound`] if `id` does not exist or is soft-deleted, or
    /// [`StorageError::Internal`] on serialization or SQLite failure.
    pub async fn update_mcp_server_cached_tools(
        &self,
        id: &str,
        tools: &[McpToolInfo],
    ) -> Result<StoredMcpServer, StorageError> {
        let cached_json = serde_json::to_string(tools)
            .map_err(StorageError::db_err("failed to serialize cached MCP tools"))?;
        let now = now_millis();

        let mut conn = self.conn.lock().await;
        conn.transaction(async |tx| {
            let updated = diesel::update(
                mcp_servers::table
                    .filter(mcp_servers::id.eq(id))
                    .filter(mcp_servers::deleted_at.is_null()),
            )
            .set((
                mcp_servers::cached_tools_json.eq(Some(&cached_json)),
                mcp_servers::updated_at.eq(now),
            ))
            .execute(tx)
            .await
            .map_err(StorageError::db_err("failed to update cached MCP tools"))?;
            if updated == 0 {
                return Err(StorageError::mcp_server_not_found(id));
            }

            let row = mcp_servers::table
                .filter(mcp_servers::id.eq(id))
                .filter(mcp_servers::deleted_at.is_null())
                .select(McpServerRow::as_select())
                .first(tx)
                .await
                .map_err(StorageError::db_err("failed to reload MCP server"))?;
            StoredMcpServer::try_from(row)
        })
        .await
    }

    /// Soft-deletes active MCP server `id` inside a transaction, stamping `deleted_at` and
    /// `updated_at` while wiping stored environment secrets (`env_json = "{}"`) and cached tools.
    ///
    /// # Errors
    /// Returns [`StorageError::NotFound`] if `id` does not exist or is already soft-deleted, or
    /// [`StorageError::Internal`] on SQLite failure.
    pub async fn delete_mcp_server(&self, id: &str) -> Result<(), StorageError> {
        let now = now_millis();
        let mut conn = self.conn.lock().await;
        conn.transaction(async |tx| {
            let affected = diesel::update(
                mcp_servers::table
                    .filter(mcp_servers::id.eq(id))
                    .filter(mcp_servers::deleted_at.is_null()),
            )
            .set((
                mcp_servers::deleted_at.eq(Some(now)),
                mcp_servers::updated_at.eq(now),
                mcp_servers::env_json.eq("{}"),
                mcp_servers::cached_tools_json.eq(None::<String>),
            ))
            .execute(tx)
            .await
            .map_err(StorageError::db_err("failed to delete MCP server"))?;
            if affected == 0 {
                return Err(StorageError::mcp_server_not_found(id));
            }
            Ok(())
        })
        .await
    }
}

/// Converts creation environment patches into a sorted map, rejecting entries missing a value.
fn build_created_env(entries: Vec<McpEnvPatch>) -> Result<BTreeMap<String, String>, StorageError> {
    let mut env = BTreeMap::new();
    for entry in entries {
        let Some(value) = entry.value else {
            return Err(StorageError::InvalidInput(format!(
                "environment variable `{}` requires a value",
                entry.key
            )));
        };
        env.insert(entry.key, value);
    }
    Ok(env)
}

/// Merges partial environment patches against `current`, preserving existing saved secret values
/// when a patch specifies `value: None`.
fn merge_env_patches(
    current: &BTreeMap<String, String>,
    patches: Vec<McpEnvPatch>,
) -> Result<BTreeMap<String, String>, StorageError> {
    let mut next = BTreeMap::new();
    for patch in patches {
        match patch.value {
            Some(value) => {
                next.insert(patch.key, value);
            }
            None => {
                let Some(existing) = current.get(&patch.key) else {
                    return Err(StorageError::InvalidInput(format!(
                        "environment variable `{}` has no existing value to preserve",
                        patch.key
                    )));
                };
                next.insert(patch.key, existing.clone());
            }
        }
    }
    Ok(next)
}

/// Maps SQLite active-name unique constraint violations into [`StorageError::Conflict`] and all
/// other Diesel errors into [`StorageError::Internal`].
fn map_mcp_write_error<'a>(
    name: &'a str,
    context: &'static str,
) -> impl FnOnce(DieselError) -> StorageError + 'a {
    move |err| match err {
        DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, _) => {
            StorageError::Conflict(format!("MCP server `{name}` already exists"))
        }
        other => StorageError::db_err(context)(other),
    }
}

impl TryFrom<McpServerRow> for StoredMcpServer {
    type Error = StorageError;

    /// Deserializes JSON columns from a database [`McpServerRow`] into a [`StoredMcpServer`].
    fn try_from(row: McpServerRow) -> Result<Self, Self::Error> {
        let args: Vec<String> = serde_json::from_str(&row.args_json)
            .map_err(StorageError::db_err("failed to decode MCP arguments"))?;
        let env: BTreeMap<String, String> = serde_json::from_str(&row.env_json)
            .map_err(StorageError::db_err("failed to decode MCP environment"))?;
        let cached_tools: Option<Vec<McpToolInfo>> = row
            .cached_tools_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(StorageError::db_err("failed to decode cached MCP tools"))?;
        let timeout_secs = u32::try_from(row.timeout_secs).unwrap_or(MCP_DEFAULT_TIMEOUT_SECS);
        Ok(Self {
            id: row.id,
            name: row.name,
            command: row.command,
            args,
            cwd: row.cwd,
            env,
            timeout_secs,
            enabled: row.enabled,
            cached_tools,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

# Soft Delete Rule

All persisted database record deletions in this repository must be soft deletes rather than hard `DELETE` statements.

## Required Checks
- **Nullable `deleted_at` column**: Every deletable database table must define a nullable `deleted_at` timestamp column (`BIGINT NULL` storing Unix epoch milliseconds) and partial indexes filtering `WHERE deleted_at IS NULL` for hot queries.
- **Never hard-delete user data**: Implement deletion by updating `deleted_at` (and `updated_at` when present) inside an atomic transaction instead of calling `diesel::delete(...)` or SQL `DELETE`.
- **Cascade soft deletes explicitly**: Because SQLite `ON DELETE CASCADE` and `ON DELETE SET NULL` triggers only fire on hard deletes, soft-deleting a parent row must explicitly soft-delete child rows and clear dependent foreign-key references (such as `settings.active_conversation_id`) in the same transaction.
- **Exclude soft-deleted rows everywhere**: All active reads, listings, counts, joins, updates, appends, and foreign-key existence checks must filter `deleted_at.is_null()` so soft-deleted records behave as absent (`NotFound` / `InvalidInput`) across the API.

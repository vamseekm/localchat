# Soft Delete Rule

Perform all persisted database record deletions as soft deletes rather than hard `DELETE` statements.

## Required Checks
- **Nullable `deleted_at` column**: Every deletable table must define a nullable `deleted_at` timestamp column (Unix epoch milliseconds) and partial indexes filtering `WHERE deleted_at IS NULL` for hot queries.
- **Never hard-delete user data**: Delete records by setting `deleted_at` (and `updated_at` when present) inside an atomic transaction instead of executing a hard SQL `DELETE`.
- **Cascade soft deletes explicitly**: Database `ON DELETE CASCADE` and `ON DELETE SET NULL` rules run only on hard deletes. Soft-deleting a parent row must explicitly soft-delete child rows and clear dependent foreign-key references in the same transaction.
- **Exclude soft-deleted rows everywhere**: All active reads, listings, counts, joins, updates, appends, and foreign-key existence checks must filter `deleted_at IS NULL` so soft-deleted records behave as absent across the API.

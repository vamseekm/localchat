# Soft Delete Preference

- **Rule**: All database deletions in `crates/storage` must always be soft deletes using a nullable `deleted_at` timestamp column rather than hard `DELETE` statements.
- **Why**: Preserves persisted history against accidental permanent data loss while keeping API semantics clean (`NotFound` on deleted records, accurate active counts, and cleared `active_conversation_id` references).
- **Enforcement**: Enforced via [_ks/rules/soft-delete.md](../../rules/soft-delete.md) and verified by `tests/storage/tests/storage.rs`.

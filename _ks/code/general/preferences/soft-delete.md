# Soft Delete Preference

- **Scope**: General coding (all persisted database record deletions)
- **Source**: User-stated durable coding preference (always use soft deletes with `deleted_at` instead of hard `DELETE`)
- **Preference**:
  - Perform all database record deletions as soft deletes using a nullable `deleted_at` timestamp column rather than hard `DELETE` statements.
  - Preserve persisted history against accidental permanent data loss while keeping API semantics clean (absent/not-found responses, accurate active counts, and cleared dependent references).

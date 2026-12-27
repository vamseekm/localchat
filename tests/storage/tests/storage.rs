use std::sync::Arc;

use protocol::{DEFAULT_TEMPERATURE, DEFAULT_TOP_P, Role, SettingsPatch, WebSource};
use storage::{Storage, StorageError};

#[tokio::test]
async fn settings_defaults_patch_validation_and_reload_preserve_state() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("nested").join("localchat.db");

    {
        let store = Storage::open(&db_path).await.unwrap();
        let initial = store.get_settings().await.unwrap();
        assert_eq!(initial.active_weight_id, None);
        assert!(initial.auto_load_last_weights);
        assert_eq!(initial.idle_unload_minutes, None);
        assert_eq!(initial.active_conversation_id, None);
        assert_eq!(initial.system_prompt, None);
        assert!((initial.temperature - DEFAULT_TEMPERATURE).abs() < 1e-6);
        assert!((initial.top_p - DEFAULT_TOP_P).abs() < 1e-6);
        assert!(initial.enable_thinking);
        assert!(initial.enable_python);
        assert_eq!(initial.conversation_count, 0);
        assert_eq!(initial.message_count, 0);
        assert_eq!(initial.storage_path, db_path.display().to_string());

        let updated = store
            .patch_settings(SettingsPatch {
                active_weight_id: Some(Some("qwen3.5-0.8b-gguf-q4_k_m".to_string())),
                auto_load_last_weights: Some(false),
                idle_unload_minutes: Some(Some(15)),
                system_prompt: Some(Some("Be concise.".to_string())),
                temperature: Some(0.35),
                top_p: Some(0.85),
                enable_thinking: Some(false),
                enable_python: Some(false),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            updated.active_weight_id.as_deref(),
            Some("qwen3.5-0.8b-gguf-q4_k_m")
        );
        assert!(!updated.auto_load_last_weights);
        assert_eq!(updated.idle_unload_minutes, Some(15));
        assert_eq!(updated.system_prompt.as_deref(), Some("Be concise."));
        assert!((updated.temperature - 0.35).abs() < 1e-6);
        assert!((updated.top_p - 0.85).abs() < 1e-6);
        assert!(!updated.enable_thinking);
        assert!(!updated.enable_python);

        // Partial patch preserves omitted fields and clears explicit null fields.
        let cleared = store
            .patch_settings(SettingsPatch {
                system_prompt: Some(None),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(cleared.system_prompt, None);
        assert_eq!(
            cleared.active_weight_id.as_deref(),
            Some("qwen3.5-0.8b-gguf-q4_k_m")
        );
        assert!(!cleared.auto_load_last_weights);
        assert_eq!(cleared.idle_unload_minutes, Some(15));
        assert!(!cleared.enable_thinking);
        assert!(!cleared.enable_python);

        // Invalid ranges are rejected without mutating saved state.
        assert!(matches!(
            store
                .patch_settings(SettingsPatch {
                    idle_unload_minutes: Some(Some(0)),
                    ..Default::default()
                })
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .patch_settings(SettingsPatch {
                    idle_unload_minutes: Some(Some(1441)),
                    ..Default::default()
                })
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .patch_settings(SettingsPatch {
                    temperature: Some(2.5),
                    ..Default::default()
                })
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .patch_settings(SettingsPatch {
                    top_p: Some(0.0),
                    ..Default::default()
                })
                .await,
            Err(StorageError::InvalidInput(_))
        ));
    }

    // Reopening from disk preserves settings cleanly.
    let reopened = Storage::open(&db_path).await.unwrap();
    let persisted = reopened.get_settings().await.unwrap();
    assert_eq!(
        persisted.active_weight_id.as_deref(),
        Some("qwen3.5-0.8b-gguf-q4_k_m")
    );
    assert!(!persisted.auto_load_last_weights);
    assert_eq!(persisted.idle_unload_minutes, Some(15));
    assert_eq!(persisted.system_prompt, None);
    assert!((persisted.temperature - 0.35).abs() < 1e-6);
    assert!((persisted.top_p - 0.85).abs() < 1e-6);
    assert!(!persisted.enable_thinking);
    assert!(!persisted.enable_python);

    // Clearing idle_unload_minutes to None persists cleanly across reopen.
    let disabled_idle = reopened
        .patch_settings(SettingsPatch {
            auto_load_last_weights: Some(true),
            idle_unload_minutes: Some(None),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(disabled_idle.idle_unload_minutes, None);
    assert!(disabled_idle.auto_load_last_weights);

    // Manual unload clears active_weight_id without changing auto_load_last_weights.
    reopened.set_active_weight_id(None).await.unwrap();
    let after_manual_clear = reopened.get_settings().await.unwrap();
    assert_eq!(after_manual_clear.active_weight_id, None);
    assert!(after_manual_clear.auto_load_last_weights);
    assert_eq!(after_manual_clear.idle_unload_minutes, None);
    reopened
        .set_active_weight_id(Some("qwen3.5-0.8b-gguf-q4_k_m".to_string()))
        .await
        .unwrap();

    reopened
        .clear_active_weight_if_matches("other-weight")
        .await
        .unwrap();
    assert_eq!(
        reopened
            .get_settings()
            .await
            .unwrap()
            .active_weight_id
            .as_deref(),
        Some("qwen3.5-0.8b-gguf-q4_k_m")
    );
    reopened
        .clear_active_weight_if_matches("qwen3.5-0.8b-gguf-q4_k_m")
        .await
        .unwrap();
    assert_eq!(
        reopened.get_settings().await.unwrap().active_weight_id,
        None
    );
}

/// Check both write orders, a lost response, and a legacy selection after reopening SQLite.
#[tokio::test]
async fn selection_tickets_survive_reopen_and_reject_stale_retries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("localchat.db");
    let store = Storage::open(&path).await.unwrap();
    let first = store.create_conversation(None, None).await.unwrap().id;
    let other = store.create_conversation(None, None).await.unwrap().id;
    let earlier = store.issue_selection_ticket().await.unwrap();
    let later = store.issue_selection_ticket().await.unwrap();
    let selection = |id: &str, ticket| SettingsPatch {
        active_conversation_id: Some(Some(id.to_string())),
        selection_ticket: ticket,
        ..Default::default()
    };

    // Reserving the later ticket leaves the older write eligible until the later choice commits.
    store
        .patch_settings(selection(&first, Some(earlier)))
        .await
        .unwrap();
    store
        .patch_settings(selection(&other, Some(later)))
        .await
        .unwrap();
    drop(store);
    let store = Storage::open(&path).await.unwrap();
    assert!(matches!(
        store.patch_settings(selection(&first, Some(earlier))).await,
        Err(StorageError::SelectionChanged)
    ));
    assert!(matches!(
        store.patch_settings(selection(&first, Some(later))).await,
        Err(StorageError::SelectionChanged)
    ));
    let replay = store
        .patch_settings(selection(&other, Some(later)))
        .await
        .unwrap();
    assert_eq!(
        replay.active_conversation_id.as_deref(),
        Some(other.as_str())
    );

    // A client without a ticket takes precedence over all tickets already issued.
    let pending = store.issue_selection_ticket().await.unwrap();
    store.patch_settings(selection(&first, None)).await.unwrap();
    assert!(matches!(
        store.patch_settings(selection(&other, Some(pending))).await,
        Err(StorageError::SelectionChanged)
    ));
    let fresh = store.issue_selection_ticket().await.unwrap();
    store
        .patch_settings(selection(&other, Some(fresh)))
        .await
        .unwrap();
    store.delete_conversation(&other).await.unwrap();
    assert!(matches!(
        store.patch_settings(selection(&other, Some(fresh))).await,
        Err(StorageError::SelectionChanged)
    ));
    assert!(
        store
            .get_settings()
            .await
            .unwrap()
            .active_conversation_id
            .is_none()
    );
}

#[tokio::test]
async fn conversations_crud_auto_title_ordering_and_soft_delete() {
    let store = Storage::in_memory().await.unwrap();

    let first = store.create_conversation(None, None).await.unwrap();
    assert_eq!(first.title, "New chat");
    assert!(first.messages.is_empty());

    let second = store
        .create_conversation(Some("Custom Title"), Some("qwen3.6-35b-a3b-gguf-ud-q4_k_m"))
        .await
        .unwrap();
    assert_eq!(second.title, "Custom Title");

    // Set active conversation to `first`.
    let settings = store
        .patch_settings(SettingsPatch {
            active_conversation_id: Some(Some(first.id.clone())),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        settings.active_conversation_id.as_deref(),
        Some(first.id.as_str())
    );

    // Appending first user message auto-titles a default "New chat" conversation.
    let user_msg = store
        .append_message(
            &first.id,
            Role::User,
            "   How does SQLite WAL mode improve local chat reads?   ",
            None,
            Some("qwen3.5-0.8b-gguf-q4_k_m"),
        )
        .await
        .unwrap();
    assert_eq!(user_msg.role, Role::User);
    assert_eq!(
        user_msg.content,
        "How does SQLite WAL mode improve local chat reads?"
    );

    let assistant_msg = store
        .append_message(
            &first.id,
            Role::Assistant,
            "WAL lets readers read while a writer appends.",
            Some("Qwen3.5 0.8B (GGUF)"),
            Some("qwen3.5-0.8b-gguf-q4_k_m"),
        )
        .await
        .unwrap();
    assert_eq!(assistant_msg.role, Role::Assistant);
    assert_eq!(
        assistant_msg.weights_name.as_deref(),
        Some("Qwen3.5 0.8B (GGUF)")
    );
    assert!(assistant_msg.id > user_msg.id);

    let loaded = store.get_conversation(&first.id).await.unwrap();
    assert_eq!(
        loaded.title,
        "How does SQLite WAL mode improve local chat reads?"
    );
    assert_eq!(loaded.messages.len(), 2);
    assert_eq!(loaded.messages[0].role, Role::User);
    assert_eq!(loaded.messages[1].role, Role::Assistant);

    // Most recently updated conversation appears first in list.
    let list = store.list_conversations().await.unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, first.id);
    assert_eq!(list[0].message_count, 2);
    assert_eq!(list[1].id, second.id);
    assert_eq!(list[1].message_count, 0);

    // Rename validation and persistence.
    assert!(matches!(
        store.rename_conversation(&first.id, "   ").await,
        Err(StorageError::InvalidInput(_))
    ));
    let renamed = store
        .rename_conversation(&first.id, "SQLite WAL checklist")
        .await
        .unwrap();
    assert_eq!(renamed.title, "SQLite WAL checklist");

    // Counts reflect both conversations and messages.
    let counts = store.get_settings().await.unwrap();
    assert_eq!(counts.conversation_count, 2);
    assert_eq!(counts.message_count, 2);

    // Soft-deleting active conversation hides it + its messages and clears active_conversation_id.
    store.delete_conversation(&first.id).await.unwrap();
    assert!(matches!(
        store.get_conversation(&first.id).await,
        Err(StorageError::NotFound(_))
    ));
    assert!(matches!(
        store.rename_conversation(&first.id, "Should fail").await,
        Err(StorageError::NotFound(_))
    ));
    assert!(matches!(
        store
            .append_message(&first.id, Role::User, "After delete", None, None)
            .await,
        Err(StorageError::NotFound(_))
    ));
    assert!(matches!(
        store.delete_conversation(&first.id).await,
        Err(StorageError::NotFound(_))
    ));
    assert!(matches!(
        store
            .patch_settings(SettingsPatch {
                active_conversation_id: Some(Some(first.id.clone())),
                ..Default::default()
            })
            .await,
        Err(StorageError::InvalidInput(_))
    ));
    let after_delete = store.get_settings().await.unwrap();
    assert_eq!(after_delete.active_conversation_id, None);
    assert_eq!(after_delete.conversation_count, 1);
    assert_eq!(after_delete.message_count, 0);
    let remaining = store.list_conversations().await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, second.id);
}

#[tokio::test]
async fn settings_web_search_toggle_and_message_sources_persist() {
    let store = Storage::in_memory().await.unwrap();

    // Web search tool defaults to enabled and persists when toggled off and back on.
    let initial = store.get_settings().await.unwrap();
    assert!(initial.enable_web_search);
    let disabled = store
        .patch_settings(SettingsPatch {
            enable_web_search: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!disabled.enable_web_search);
    let enabled = store
        .patch_settings(SettingsPatch {
            enable_web_search: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(enabled.enable_web_search);

    // Cited web sources round-trip on assistant messages while omitting empty lists.
    let conv = store.create_conversation(None, None).await.unwrap();
    let sources = vec![protocol::WebSource {
        title: "Rust Reference".to_string(),
        url: "https://doc.rust-lang.org/reference/".to_string(),
        snippet: Some("Language reference".to_string()),
    }];
    let saved = store
        .append_message_with_sources(
            &conv.id,
            Role::Assistant,
            "Rust guarantees memory safety [1].",
            Some("Qwen3.5 0.8B"),
            None,
            &sources,
        )
        .await
        .unwrap();
    assert_eq!(saved.sources, sources);

    let reloaded = store.get_conversation(&conv.id).await.unwrap();
    assert_eq!(reloaded.messages.len(), 1);
    assert_eq!(reloaded.messages[0].sources, sources);
}

#[tokio::test]
async fn replace_last_assistant_message_soft_deletes_atomically_and_enforces_cas() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("localchat.db");

    let (conv_id, first_id, second_id, third_id) = {
        let store = Arc::new(Storage::open(&db_path).await.unwrap());
        let conv = store
            .create_conversation(Some("Keep Title"), Some("old-weight"))
            .await
            .unwrap();
        let empty = store.create_conversation(None, None).await.unwrap();

        // Reject invalid inputs before modifying SQLite.
        assert!(matches!(
            store
                .replace_last_assistant_message(&empty.id, 1, "   ", None, None, &[])
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .replace_last_assistant_message(&empty.id, 0, "Reply", None, None, &[])
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .replace_last_assistant_message(&empty.id, -3, "Reply", None, None, &[])
                .await,
            Err(StorageError::InvalidInput(_))
        ));

        // Reject empty and unknown conversations cleanly.
        assert!(matches!(
            store
                .replace_last_assistant_message(&empty.id, 1, "Reply", None, None, &[])
                .await,
            Err(StorageError::Conflict(_))
        ));
        assert!(matches!(
            store
                .replace_last_assistant_message("missing-conv", 1, "Reply", None, None, &[])
                .await,
            Err(StorageError::NotFound(_))
        ));

        let user = store
            .append_message(&conv.id, Role::User, "Explain WAL mode", None, None)
            .await
            .unwrap();
        // Latest message is a user prompt, so replacing fails with Conflict.
        assert!(matches!(
            store
                .replace_last_assistant_message(&conv.id, user.id, "Reply", None, None, &[])
                .await,
            Err(StorageError::Conflict(_))
        ));

        let old_sources = vec![WebSource {
            title: "Old Source".to_string(),
            url: "https://example.com/old".to_string(),
            snippet: None,
        }];
        let first = store
            .append_message_with_sources(
                &conv.id,
                Role::Assistant,
                "First draft",
                Some("Old Weights"),
                Some("old-weight"),
                &old_sources,
            )
            .await
            .unwrap();

        // Replacing with a stale or non-matching ID leaves the active reply unchanged.
        assert!(matches!(
            store
                .replace_last_assistant_message(&conv.id, user.id, "Wrong id", None, None, &[])
                .await,
            Err(StorageError::Conflict(_))
        ));
        assert!(matches!(
            store
                .replace_last_assistant_message(
                    &conv.id,
                    first.id + 99,
                    "Wrong id",
                    None,
                    None,
                    &[]
                )
                .await,
            Err(StorageError::Conflict(_))
        ));

        // Atomic replacement soft-deletes `first`, inserts `second`, updates weights/sources,
        // preserves title, and keeps active message counts exact.
        let new_sources = vec![WebSource {
            title: "SQLite WAL".to_string(),
            url: "https://www.sqlite.org/wal.html".to_string(),
            snippet: Some("WAL documentation".to_string()),
        }];
        let second = store
            .replace_last_assistant_message(
                &conv.id,
                first.id,
                "  Second draft with leading spaces",
                Some("New Weights"),
                Some("new-weight"),
                &new_sources,
            )
            .await
            .unwrap();
        assert!(second.id > first.id);
        assert_eq!(second.role, Role::Assistant);
        assert_eq!(second.content, "  Second draft with leading spaces");
        assert_eq!(second.weights_name.as_deref(), Some("New Weights"));
        assert_eq!(second.sources, new_sources);

        let loaded = store.get_conversation(&conv.id).await.unwrap();
        assert_eq!(loaded.title, "Keep Title");
        assert_eq!(loaded.weight_id.as_deref(), Some("new-weight"));
        assert_eq!(loaded.messages.len(), 2);
        assert_eq!(loaded.messages[0].id, user.id);
        assert_eq!(loaded.messages[1], second);

        let list = store.list_conversations().await.unwrap();
        let summary = list.iter().find(|c| c.id == conv.id).unwrap();
        assert_eq!(summary.message_count, 2);
        assert_eq!(store.get_settings().await.unwrap().message_count, 2);

        // Stale CAS retry with `first.id` fails cleanly with Conflict.
        assert!(matches!(
            store
                .replace_last_assistant_message(&conv.id, first.id, "Stale retry", None, None, &[])
                .await,
            Err(StorageError::Conflict(_))
        ));

        // Back-to-back detached replacement via `spawn_replace_last_assistant_message` replaces
        // `second` with `third`, clears sources when empty, and preserves `weight_id` when None.
        let third = store
            .spawn_replace_last_assistant_message(
                conv.id.clone(),
                second.id,
                "Third draft".to_string(),
                Some("Third Weights".to_string()),
                None,
                Vec::new(),
            )
            .await
            .unwrap();
        assert!(third.id > second.id);
        assert!(third.sources.is_empty());

        let after_third = store.get_conversation(&conv.id).await.unwrap();
        assert_eq!(after_third.weight_id.as_deref(), Some("new-weight"));
        assert_eq!(after_third.messages.len(), 2);
        assert_eq!(after_third.messages[1], third);
        assert_eq!(store.get_settings().await.unwrap().message_count, 2);

        (conv.id, first.id, second.id, third.id)
    };

    // Reopening from disk preserves the latest active replacement and accurate counts.
    let reopened = Storage::open(&db_path).await.unwrap();
    let persisted = reopened.get_conversation(&conv_id).await.unwrap();
    assert_eq!(persisted.messages.len(), 2);
    assert_eq!(persisted.messages[1].id, third_id);
    assert_eq!(persisted.messages[1].content, "Third draft");
    assert_eq!(reopened.get_settings().await.unwrap().message_count, 2);
    assert!(first_id < second_id && second_id < third_id);

    // Appending a follow-up user prompt makes the previous assistant ID stale for replacement.
    reopened
        .append_message(&conv_id, Role::User, "Follow up", None, None)
        .await
        .unwrap();
    assert!(matches!(
        reopened
            .replace_last_assistant_message(&conv_id, third_id, "Too late", None, None, &[])
            .await,
        Err(StorageError::Conflict(_))
    ));

    // Soft-deleting the conversation causes replacement to return NotFound.
    reopened.delete_conversation(&conv_id).await.unwrap();
    assert!(matches!(
        reopened
            .replace_last_assistant_message(&conv_id, third_id, "After delete", None, None, &[])
            .await,
        Err(StorageError::NotFound(_))
    ));
}

#[tokio::test]
async fn open_in_dir_creates_localchat_db() {
    let dir = tempfile::tempdir().unwrap();
    let store = Storage::open_in_dir(dir.path()).await.unwrap();
    let expected = dir.path().join("localchat.db");

    assert!(expected.is_file());
    assert_eq!(
        store.get_settings().await.unwrap().storage_path,
        expected.display().to_string()
    );
}

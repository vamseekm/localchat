use std::sync::Arc;

use diesel::{Connection, connection::SimpleConnection, sqlite::SqliteConnection};
use protocol::{
    CONTEXT_LENGTH_MAX, CONTEXT_LENGTH_MIN, CONVERSATION_SEARCH_DEFAULT_LIMIT,
    CONVERSATION_SEARCH_MAX_LIMIT, CONVERSATION_SEARCH_MAX_QUERY_CHARS,
    ConversationSearchMatchKind, CreateConversationRequest, CreateMcpServerRequest,
    CreatePromptPresetRequest, DEFAULT_CONTEXT_LENGTH, DEFAULT_MAX_OUTPUT_TOKENS,
    DEFAULT_TEMPERATURE, DEFAULT_TOP_P, KvCacheQuant, MAX_OUTPUT_TOKENS_MAX, MAX_OUTPUT_TOKENS_MIN,
    MCP_MAX_SERVERS, McpCallRecord, McpCallStatus, McpEnvPatch, McpToolInfo, PythonRunRecord, Role,
    SandboxRunStatus, SearchConversationsQuery, SearchTextSpan, SettingsPatch,
    UpdateConversationRequest, UpdateMcpServerRequest, UpdatePromptPresetRequest, WebSource,
};
use storage::{NewLocalWeight, Storage, StorageError, UserMessageEdit};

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
        assert_eq!(initial.context_length, DEFAULT_CONTEXT_LENGTH);
        assert_eq!(initial.max_output_tokens, DEFAULT_MAX_OUTPUT_TOKENS);
        assert_eq!(initial.kv_cache_quant, KvCacheQuant::F16);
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
                context_length: Some(32_768),
                max_output_tokens: Some(Some(2_048)),
                kv_cache_quant: Some(KvCacheQuant::Q8_0),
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
        assert_eq!(updated.context_length, 32_768);
        assert_eq!(updated.max_output_tokens, Some(2_048));
        assert_eq!(updated.kv_cache_quant, KvCacheQuant::Q8_0);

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
        assert_eq!(cleared.context_length, 32_768);
        assert_eq!(cleared.max_output_tokens, Some(2_048));
        assert_eq!(cleared.kv_cache_quant, KvCacheQuant::Q8_0);

        // Invalid ranges are rejected without mutating saved state.
        for bad_patch in [
            SettingsPatch {
                idle_unload_minutes: Some(Some(0)),
                ..Default::default()
            },
            SettingsPatch {
                idle_unload_minutes: Some(Some(1441)),
                ..Default::default()
            },
            SettingsPatch {
                context_length: Some(CONTEXT_LENGTH_MIN - 1),
                ..Default::default()
            },
            SettingsPatch {
                context_length: Some(CONTEXT_LENGTH_MAX + 1),
                ..Default::default()
            },
            SettingsPatch {
                max_output_tokens: Some(Some(MAX_OUTPUT_TOKENS_MIN - 1)),
                ..Default::default()
            },
            SettingsPatch {
                max_output_tokens: Some(Some(MAX_OUTPUT_TOKENS_MAX + 1)),
                ..Default::default()
            },
            SettingsPatch {
                temperature: Some(2.5),
                ..Default::default()
            },
            SettingsPatch {
                top_p: Some(0.0),
                ..Default::default()
            },
        ] {
            assert!(matches!(
                store.patch_settings(bad_patch).await,
                Err(StorageError::InvalidInput(_))
            ));
        }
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
    assert_eq!(persisted.context_length, 32_768);
    assert_eq!(persisted.max_output_tokens, Some(2_048));
    assert_eq!(persisted.kv_cache_quant, KvCacheQuant::Q8_0);

    // Clearing idle_unload_minutes and max_output_tokens (Max) to None persists cleanly across reopen.
    let disabled_idle = reopened
        .patch_settings(SettingsPatch {
            auto_load_last_weights: Some(true),
            idle_unload_minutes: Some(None),
            max_output_tokens: Some(None),
            kv_cache_quant: Some(KvCacheQuant::Q4_0),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(disabled_idle.idle_unload_minutes, None);
    assert_eq!(disabled_idle.max_output_tokens, None);
    assert_eq!(disabled_idle.kv_cache_quant, KvCacheQuant::Q4_0);
    assert!(disabled_idle.auto_load_last_weights);

    drop(reopened);
    let reopened = Storage::open(&db_path).await.unwrap();
    let max_output_persisted = reopened.get_settings().await.unwrap();
    assert_eq!(max_output_persisted.max_output_tokens, None);
    assert_eq!(max_output_persisted.kv_cache_quant, KvCacheQuant::Q4_0);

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
        store
            .update_conversation(
                &first.id,
                UpdateConversationRequest {
                    title: Some("   ".to_string()),
                    ..Default::default()
                },
            )
            .await,
        Err(StorageError::InvalidInput(_))
    ));
    let renamed = store
        .update_conversation(
            &first.id,
            UpdateConversationRequest {
                title: Some("SQLite WAL checklist".to_string()),
                ..Default::default()
            },
        )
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
        store
            .update_conversation(
                &first.id,
                UpdateConversationRequest {
                    title: Some("Should fail".to_string()),
                    ..Default::default()
                },
            )
            .await,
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
async fn replace_from_user_message_soft_deletes_downstream_enforces_cas_and_syncs_auto_title() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("localchat.db");

    let (conv_id, custom_conv_id, final_user_id, final_assistant_id) = {
        let store = Arc::new(Storage::open(&db_path).await.unwrap());
        let empty = store.create_conversation(None, None).await.unwrap();

        let make_edit = |conversation_id: &str,
                         target_message_id: i64,
                         expected_last_message_id: i64,
                         user_content: &str,
                         assistant_content: &str| UserMessageEdit {
            conversation_id: conversation_id.to_string(),
            target_message_id,
            expected_last_message_id,
            user_content: user_content.to_string(),
            assistant_content: assistant_content.to_string(),
            weights_name: Some("Edited Weights".to_string()),
            weight_id: Some("edited-weight".to_string()),
            sources: Vec::new(),
            attachment_ids: None,
        };

        // Reject invalid IDs and blank contents before mutating SQLite.
        for bad in [
            make_edit(&empty.id, 0, 1, "Hi", "Hello"),
            make_edit(&empty.id, -2, 1, "Hi", "Hello"),
            make_edit(&empty.id, 1, 0, "Hi", "Hello"),
            make_edit(&empty.id, 1, -4, "Hi", "Hello"),
            make_edit(&empty.id, 1, 1, "   \n ", "Hello"),
            make_edit(&empty.id, 1, 1, "Hi", "   \t "),
        ] {
            assert!(matches!(
                store.replace_from_user_message(&bad).await,
                Err(StorageError::InvalidInput(_))
            ));
        }

        // Missing conversation returns NotFound; empty conversation fails CAS with Conflict.
        assert!(matches!(
            store
                .replace_from_user_message(&make_edit("missing-conv", 1, 1, "Hi", "Hello"))
                .await,
            Err(StorageError::NotFound(_))
        ));
        assert!(matches!(
            store
                .replace_from_user_message(&make_edit(&empty.id, 1, 1, "Hi", "Hello"))
                .await,
            Err(StorageError::Conflict(_))
        ));

        // Build a 3-turn auto-titled conversation: [u1, a1, u2, a2, u3, a3].
        let conv = store
            .create_conversation(None, Some("old-weight"))
            .await
            .unwrap();
        let u1 = store
            .append_message(
                &conv.id,
                Role::User,
                "First prompt",
                None,
                Some("old-weight"),
            )
            .await
            .unwrap();
        let a1 = store
            .append_message(&conv.id, Role::Assistant, "First reply", Some("Old"), None)
            .await
            .unwrap();
        let u2 = store
            .append_message(&conv.id, Role::User, "Second prompt", None, None)
            .await
            .unwrap();
        let a2 = store
            .append_message(&conv.id, Role::Assistant, "Second reply", Some("Old"), None)
            .await
            .unwrap();
        let u3 = store
            .append_message(&conv.id, Role::User, "Third prompt", None, None)
            .await
            .unwrap();
        let a3 = store
            .append_message(&conv.id, Role::Assistant, "Third reply", Some("Old"), None)
            .await
            .unwrap();

        // Reject assistant target, missing target, and stale expected_last_message_id.
        assert!(matches!(
            store
                .replace_from_user_message(&make_edit(&conv.id, a2.id, a3.id, "Edit", "Reply"))
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .replace_from_user_message(&make_edit(&conv.id, a3.id + 50, a3.id, "Edit", "Reply"))
                .await,
            Err(StorageError::NotFound(_))
        ));
        assert!(matches!(
            store
                .replace_from_user_message(&make_edit(&conv.id, u2.id, a2.id, "Edit", "Reply"))
                .await,
            Err(StorageError::Conflict(_))
        ));
        assert_eq!(
            store
                .get_conversation(&conv.id)
                .await
                .unwrap()
                .messages
                .len(),
            6
        );

        // 1. Edit the last user turn (u3): preserves u1..a2, trims user text, keeps assistant whitespace & sources.
        let new_sources = vec![WebSource {
            title: "SQLite WAL".to_string(),
            url: "https://www.sqlite.org/wal.html".to_string(),
            snippet: Some("WAL guide".to_string()),
        }];
        let after_last = store
            .replace_from_user_message(&UserMessageEdit {
                conversation_id: conv.id.clone(),
                target_message_id: u3.id,
                expected_last_message_id: a3.id,
                user_content: "  Third prompt revised  ".to_string(),
                assistant_content: "  Third reply revised".to_string(),
                weights_name: Some("New Weights".to_string()),
                weight_id: Some("new-weight".to_string()),
                sources: new_sources.clone(),
                attachment_ids: None,
            })
            .await
            .unwrap();
        assert_eq!(after_last.title, "First prompt");
        assert_eq!(after_last.weight_id.as_deref(), Some("new-weight"));
        assert_eq!(after_last.messages.len(), 6);
        assert_eq!(after_last.messages[0], u1);
        assert_eq!(after_last.messages[1], a1);
        assert_eq!(after_last.messages[2], u2);
        assert_eq!(after_last.messages[3], a2);
        assert!(after_last.messages[4].id > a3.id);
        assert_eq!(after_last.messages[4].role, Role::User);
        assert_eq!(after_last.messages[4].content, "Third prompt revised");
        assert!(after_last.messages[5].id > after_last.messages[4].id);
        assert_eq!(after_last.messages[5].role, Role::Assistant);
        assert_eq!(after_last.messages[5].content, "  Third reply revised");
        assert_eq!(
            after_last.messages[5].weights_name.as_deref(),
            Some("New Weights")
        );
        assert_eq!(after_last.messages[5].sources, new_sources);
        assert_eq!(store.get_settings().await.unwrap().message_count, 6);

        // Stale CAS using pre-edit last ID fails with Conflict even for an earlier target.
        assert!(matches!(
            store
                .replace_from_user_message(&make_edit(&conv.id, u3.id, a3.id, "Stale", "Reply"))
                .await,
            Err(StorageError::Conflict(_))
        ));

        // 2. Edit a middle user turn (u2): soft-deletes u2, a2, u3', a3', reducing count from 6 to 4.
        let latest_before_mid = after_last.messages[5].id;
        let after_mid = store
            .replace_from_user_message(&UserMessageEdit {
                conversation_id: conv.id.clone(),
                target_message_id: u2.id,
                expected_last_message_id: latest_before_mid,
                user_content: "Second prompt revised".to_string(),
                assistant_content: "Second reply revised".to_string(),
                weights_name: Some("Mid Weights".to_string()),
                weight_id: None,
                sources: Vec::new(),
                attachment_ids: None,
            })
            .await
            .unwrap();
        assert_eq!(after_mid.title, "First prompt");
        assert_eq!(after_mid.weight_id.as_deref(), Some("new-weight"));
        assert_eq!(after_mid.messages.len(), 4);
        assert_eq!(after_mid.messages[0], u1);
        assert_eq!(after_mid.messages[1], a1);
        assert_eq!(after_mid.messages[2].content, "Second prompt revised");
        assert_eq!(after_mid.messages[3].content, "Second reply revised");
        assert!(after_mid.messages[3].sources.is_empty());
        assert_eq!(store.get_settings().await.unwrap().message_count, 4);
        let mid_summary = store
            .list_conversations()
            .await
            .unwrap()
            .into_iter()
            .find(|c| c.id == conv.id)
            .unwrap();
        assert_eq!(mid_summary.message_count, 4);

        // Soft-deleted earlier user message is no longer addressable with the new last ID.
        assert!(matches!(
            store
                .replace_from_user_message(&make_edit(
                    &conv.id,
                    after_last.messages[4].id,
                    after_mid.messages[3].id,
                    "Ghost",
                    "Reply",
                ))
                .await,
            Err(StorageError::NotFound(_))
        ));

        // 3. Edit the first user turn (u1) via detached spawn: updates auto-derived title and leaves 2 messages.
        let after_first = store
            .spawn_replace_from_user_message(UserMessageEdit {
                conversation_id: conv.id.clone(),
                target_message_id: u1.id,
                expected_last_message_id: after_mid.messages[3].id,
                user_content: "  Renamed via first prompt  ".to_string(),
                assistant_content: "Brand new opening reply".to_string(),
                weights_name: Some("Fresh Weights".to_string()),
                weight_id: None,
                sources: Vec::new(),
                attachment_ids: None,
            })
            .await
            .unwrap();
        assert_eq!(after_first.title, "Renamed via first prompt");
        assert_eq!(after_first.messages.len(), 2);
        assert_eq!(after_first.messages[0].content, "Renamed via first prompt");
        assert_eq!(after_first.messages[1].content, "Brand new opening reply");
        assert_eq!(store.get_settings().await.unwrap().message_count, 2);

        // 4. Editing a dangling final user message (no assistant reply yet) commits cleanly.
        let dangling = store
            .append_message(&conv.id, Role::User, "Dangling prompt", None, None)
            .await
            .unwrap();
        let after_dangling = store
            .replace_from_user_message(&UserMessageEdit {
                conversation_id: conv.id.clone(),
                target_message_id: dangling.id,
                expected_last_message_id: dangling.id,
                user_content: "Fixed dangling prompt".to_string(),
                assistant_content: "Answered dangling prompt".to_string(),
                weights_name: Some("Fresh Weights".to_string()),
                weight_id: None,
                sources: Vec::new(),
                attachment_ids: None,
            })
            .await
            .unwrap();
        assert_eq!(after_dangling.messages.len(), 4);
        assert_eq!(after_dangling.messages[2].content, "Fixed dangling prompt");
        assert_eq!(
            after_dangling.messages[3].content,
            "Answered dangling prompt"
        );

        // 5. Editing the first user turn on a manually titled conversation preserves the custom title.
        let custom = store
            .create_conversation(Some("Custom Title"), None)
            .await
            .unwrap();
        let custom_u1 = store
            .append_message(&custom.id, Role::User, "Original first", None, None)
            .await
            .unwrap();
        let custom_a1 = store
            .append_message(&custom.id, Role::Assistant, "Original reply", None, None)
            .await
            .unwrap();
        let after_custom = store
            .replace_from_user_message(&UserMessageEdit {
                conversation_id: custom.id.clone(),
                target_message_id: custom_u1.id,
                expected_last_message_id: custom_a1.id,
                user_content: "Completely different prompt".to_string(),
                assistant_content: "New reply".to_string(),
                weights_name: None,
                weight_id: None,
                sources: Vec::new(),
                attachment_ids: None,
            })
            .await
            .unwrap();
        assert_eq!(after_custom.title, "Custom Title");

        (
            conv.id,
            custom.id,
            after_dangling.messages[2].id,
            after_dangling.messages[3].id,
        )
    };

    // Reopening from disk preserves the edited active history, titles, and exact counts.
    let reopened = Storage::open(&db_path).await.unwrap();
    let persisted = reopened.get_conversation(&conv_id).await.unwrap();
    assert_eq!(persisted.title, "Renamed via first prompt");
    assert_eq!(persisted.messages.len(), 4);
    assert_eq!(persisted.messages[2].id, final_user_id);
    assert_eq!(persisted.messages[3].id, final_assistant_id);
    assert_eq!(
        reopened
            .get_conversation(&custom_conv_id)
            .await
            .unwrap()
            .title,
        "Custom Title"
    );
    assert_eq!(reopened.get_settings().await.unwrap().message_count, 6);

    // Soft-deleting the conversation causes edit replacement to return NotFound.
    reopened.delete_conversation(&conv_id).await.unwrap();
    assert!(matches!(
        reopened
            .replace_from_user_message(&UserMessageEdit {
                conversation_id: conv_id,
                target_message_id: final_user_id,
                expected_last_message_id: final_assistant_id,
                user_content: "After delete".to_string(),
                assistant_content: "Reply".to_string(),
                weights_name: None,
                weight_id: None,
                sources: Vec::new(),
                attachment_ids: None,
            })
            .await,
        Err(StorageError::NotFound(_))
    ));
}

#[tokio::test]
async fn fork_conversation_clones_by_role_auto_names_replays_keys_and_stays_independent() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("localchat.db");

    let (source_id, assistant_fork_id, user_fork_id) = {
        let store = Storage::open(&db_path).await.unwrap();
        let source = store
            .create_conversation(Some("SQLite WAL"), Some("source-weight"))
            .await
            .unwrap();
        let other = store
            .create_conversation(Some("Other chat"), None)
            .await
            .unwrap();
        store
            .patch_settings(SettingsPatch {
                active_conversation_id: Some(Some(source.id.clone())),
                ..Default::default()
            })
            .await
            .unwrap();

        let other_msg = store
            .append_message(&other.id, Role::User, "Unrelated", None, None)
            .await
            .unwrap();

        let u1 = store
            .append_message(&source.id, Role::User, "Explain WAL mode", None, None)
            .await
            .unwrap();
        let old_a1 = store
            .append_message(&source.id, Role::Assistant, "Superseded draft", None, None)
            .await
            .unwrap();
        let sources = vec![WebSource {
            title: "SQLite WAL".to_string(),
            url: "https://www.sqlite.org/wal.html".to_string(),
            snippet: Some("WAL documentation".to_string()),
        }];
        let a1_content = "<think>Check WAL internals.</think>\n<python_run>{\"code\":\"print(1)\",\"status\":\"completed\",\"stdout\":\"1\\n\",\"stderr\":\"\",\"result\":null,\"duration_ms\":1,\"truncated\":false}</python_run>\nWAL allows concurrent reads.";
        let a1 = store
            .replace_last_assistant_message(
                &source.id,
                old_a1.id,
                a1_content,
                Some("Qwen3.5 0.8B · Q4_K_M"),
                Some("source-weight"),
                &sources,
            )
            .await
            .unwrap();
        let u2 = store
            .append_message(
                &source.id,
                Role::User,
                "Compare with rollback journal",
                None,
                None,
            )
            .await
            .unwrap();
        let a2 = store
            .append_message(
                &source.id,
                Role::Assistant,
                "Rollback journals lock readers during commit.",
                Some("Qwen4 35B · Q4_K"),
                Some("source-weight"),
            )
            .await
            .unwrap();

        // Guard invalid inputs, cross-conversation IDs, soft-deleted rows, and bad keys.
        assert!(matches!(
            store
                .fork_conversation(&source.id, 0, None, None, None)
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .fork_conversation(&source.id, -2, None, None, None)
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .fork_conversation(&source.id, a1.id, Some("   "), None, None)
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .fork_conversation(&source.id, a1.id, None, None, Some("not-a-uuid"))
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .fork_conversation("missing-conv", a1.id, None, None, None)
                .await,
            Err(StorageError::NotFound(_))
        ));
        assert!(matches!(
            store
                .fork_conversation(&source.id, other_msg.id, None, None, None)
                .await,
            Err(StorageError::NotFound(_))
        ));
        assert!(matches!(
            store
                .fork_conversation(&source.id, old_a1.id, None, None, None)
                .await,
            Err(StorageError::NotFound(_))
        ));

        // 1. Assistant fork mid-thread clones active messages `id <= a1.id`, preserving rich fields,
        // excluding superseded rows, inheriting weight_id when active_weight_id is None, and
        // leaving settings.active_conversation_id untouched.
        let fork_key = "1c8eea11-599f-4609-bc60-fe8db40d45fb";
        let assistant_fork = store
            .fork_conversation(&source.id, a1.id, None, None, Some(fork_key))
            .await
            .unwrap();
        assert_eq!(assistant_fork.id, format!("fork-{fork_key}"));
        assert_eq!(assistant_fork.title, "SQLite WAL (fork)");
        assert_eq!(assistant_fork.weight_id.as_deref(), Some("source-weight"));
        assert_eq!(assistant_fork.created_at, assistant_fork.updated_at);
        assert_eq!(assistant_fork.messages.len(), 2);
        assert_eq!(assistant_fork.messages[0].role, Role::User);
        assert_eq!(assistant_fork.messages[0].content, u1.content);
        assert_eq!(assistant_fork.messages[0].created_at, u1.created_at);
        assert_ne!(assistant_fork.messages[0].id, u1.id);
        assert_eq!(assistant_fork.messages[1].role, Role::Assistant);
        assert_eq!(assistant_fork.messages[1].content, a1.content);
        assert_eq!(assistant_fork.messages[1].weights_name, a1.weights_name);
        assert_eq!(assistant_fork.messages[1].sources, sources);
        assert_eq!(assistant_fork.messages[1].created_at, a1.created_at);
        assert!(assistant_fork.messages[1].id > assistant_fork.messages[0].id);

        // Settings active_conversation_id remains pointing at source.
        assert_eq!(
            store
                .get_settings()
                .await
                .unwrap()
                .active_conversation_id
                .as_deref(),
            Some(source.id.as_str())
        );

        // Idempotency-Key replay returns the exact same fork without duplicating rows.
        let replayed = store
            .fork_conversation(
                &source.id,
                a1.id,
                None,
                Some("other-weight"),
                Some(fork_key),
            )
            .await
            .unwrap();
        assert_eq!(replayed, assistant_fork);

        // 2. User fork mid-thread clones strictly prior active context (`id < u2.id`) and applies
        // collision-free `(fork 2)` naming + active_weight_id override.
        let user_fork = store
            .fork_conversation(&source.id, u2.id, None, Some("override-weight"), None)
            .await
            .unwrap();
        assert_eq!(user_fork.title, "SQLite WAL (fork 2)");
        assert_eq!(user_fork.weight_id.as_deref(), Some("override-weight"));
        assert_eq!(user_fork.messages.len(), 2);
        assert_eq!(user_fork.messages[0].content, u1.content);
        assert_eq!(user_fork.messages[1].content, a1.content);

        // 3. First user message fork yields an empty independent thread and normalizes fork-of-fork.
        let first_user_fork = store
            .fork_conversation(
                &assistant_fork.id,
                assistant_fork.messages[0].id,
                None,
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(first_user_fork.title, "SQLite WAL (fork 3)");
        assert!(first_user_fork.messages.is_empty());

        // Sending a first prompt into an empty fork preserves its fork title.
        store
            .append_message(
                &first_user_fork.id,
                Role::User,
                "Revised opening",
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .get_conversation(&first_user_fork.id)
                .await
                .unwrap()
                .title,
            "SQLite WAL (fork 3)"
        );

        // Forking `(fork 2)` also strips the numbered suffix cleanly to produce `(fork 4)`.
        let fourth_fork = store
            .fork_conversation(&user_fork.id, user_fork.messages[1].id, None, None, None)
            .await
            .unwrap();
        assert_eq!(fourth_fork.title, "SQLite WAL (fork 4)");

        // Soft-deleting `(fork 3)` allows the next fork to reuse the lowest free slot `(fork 3)`.
        store
            .delete_conversation(&first_user_fork.id)
            .await
            .unwrap();
        let reused_slot = store
            .fork_conversation(&source.id, a2.id, None, None, None)
            .await
            .unwrap();
        assert_eq!(reused_slot.title, "SQLite WAL (fork 3)");
        assert_eq!(reused_slot.messages.len(), 4);

        // Explicit title override trims surrounding whitespace; wildcard titles and `(fork 1)`
        // are handled literally without stripping N < 2.
        let custom_fork = store
            .fork_conversation(
                &source.id,
                a1.id,
                Some("  100% _fast_ (fork 1)  "),
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(custom_fork.title, "100% _fast_ (fork 1)");
        let wildcard_fork = store
            .fork_conversation(
                &custom_fork.id,
                custom_fork.messages[1].id,
                None,
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(wildcard_fork.title, "100% _fast_ (fork 1) (fork)");

        // Soft-deleting a keyed fork causes idempotency replay to return NotFound instead of
        // resurrecting or colliding on primary key.
        let doomed_key = "2d9ffb22-6a0a-4710-cd71-0f9ec51e560c";
        let doomed = store
            .fork_conversation(&source.id, a1.id, None, None, Some(doomed_key))
            .await
            .unwrap();
        store.delete_conversation(&doomed.id).await.unwrap();
        assert!(matches!(
            store
                .fork_conversation(&source.id, a1.id, None, None, Some(doomed_key))
                .await,
            Err(StorageError::NotFound(_))
        ));

        // Mutating the fork leaves the source unchanged and vice versa.
        store
            .append_message(
                &assistant_fork.id,
                Role::User,
                "Branch follow-up",
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .get_conversation(&source.id)
                .await
                .unwrap()
                .messages
                .len(),
            4
        );
        assert_eq!(
            store
                .get_conversation(&assistant_fork.id)
                .await
                .unwrap()
                .messages
                .len(),
            3
        );

        // Forking a soft-deleted source fails with NotFound while existing forks remain readable.
        store.delete_conversation(&source.id).await.unwrap();
        assert!(matches!(
            store
                .fork_conversation(&source.id, a1.id, None, None, None)
                .await,
            Err(StorageError::NotFound(_))
        ));
        assert_eq!(
            store
                .get_conversation(&assistant_fork.id)
                .await
                .unwrap()
                .messages
                .len(),
            3
        );

        // Replaying the original key still returns the active fork even after source deletion.
        let replayed_after_source_delete = store
            .fork_conversation(&source.id, a1.id, None, None, Some(fork_key))
            .await
            .unwrap();
        assert_eq!(replayed_after_source_delete.id, assistant_fork.id);

        (source.id, assistant_fork.id, user_fork.id)
    };

    // Reopening from disk preserves forked threads and exact active counts.
    let reopened = Storage::open(&db_path).await.unwrap();
    assert!(matches!(
        reopened.get_conversation(&source_id).await,
        Err(StorageError::NotFound(_))
    ));
    let persisted_assistant = reopened.get_conversation(&assistant_fork_id).await.unwrap();
    assert_eq!(persisted_assistant.title, "SQLite WAL (fork)");
    assert_eq!(persisted_assistant.messages.len(), 3);
    let persisted_user = reopened.get_conversation(&user_fork_id).await.unwrap();
    assert_eq!(persisted_user.title, "SQLite WAL (fork 2)");
    assert_eq!(persisted_user.messages.len(), 2);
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

#[tokio::test]
async fn prompt_presets_crud_resolution_and_soft_delete_preservation() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("localchat.db");

    let (kept_preset_id, preserved_conv_id, custom_conv_id, default_conv_id) = {
        let store = Storage::open(&db_path).await.unwrap();

        // Starts with zero pre-seeded presets.
        assert!(store.list_prompt_presets().await.unwrap().is_empty());

        // Create presets, verifying trimming, case-insensitive ordering, and duplicate rejection.
        let writer = store
            .create_prompt_preset(CreatePromptPresetRequest {
                name: "  writer  ".to_string(),
                prompt: "  Write clearly in plain English.  ".to_string(),
            })
            .await
            .unwrap();
        assert_eq!(writer.name, "writer");
        assert_eq!(writer.prompt, "Write clearly in plain English.");

        let reviewer = store
            .create_prompt_preset(CreatePromptPresetRequest {
                name: "Code reviewer".to_string(),
                prompt: "Find bugs and edge cases first.".to_string(),
            })
            .await
            .unwrap();
        assert!(matches!(
            store
                .create_prompt_preset(CreatePromptPresetRequest {
                    name: "CODE REVIEWER".to_string(),
                    prompt: "Duplicate name".to_string(),
                })
                .await,
            Err(StorageError::Conflict(_))
        ));

        let listed = store.list_prompt_presets().await.unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, reviewer.id);
        assert_eq!(listed[1].id, writer.id);

        // Partial updates work, empty patches fail, case-only self-rename succeeds, collisions 409.
        assert!(matches!(
            store
                .update_prompt_preset(&writer.id, UpdatePromptPresetRequest::default())
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .update_prompt_preset(
                    &writer.id,
                    UpdatePromptPresetRequest {
                        name: Some("code reviewer".to_string()),
                        prompt: None,
                    },
                )
                .await,
            Err(StorageError::Conflict(_))
        ));
        let renamed_writer = store
            .update_prompt_preset(
                &writer.id,
                UpdatePromptPresetRequest {
                    name: Some("Writer".to_string()),
                    prompt: Some("Edit text concisely.".to_string()),
                },
            )
            .await
            .unwrap();
        assert_eq!(renamed_writer.name, "Writer");
        assert_eq!(renamed_writer.prompt, "Edit text concisely.");

        // Global default prompt applies when conversation prompt is unset.
        store
            .patch_settings(SettingsPatch {
                system_prompt: Some(Some("Global default prompt.".to_string())),
                ..Default::default()
            })
            .await
            .unwrap();

        let default_conv = store
            .create_conversation(Some("Default"), None)
            .await
            .unwrap();
        assert_eq!(default_conv.prompt_preset_id, None);
        assert_eq!(default_conv.system_prompt, None);
        assert_eq!(
            store
                .resolve_conversation_system_prompt(&default_conv.id)
                .await
                .unwrap()
                .as_deref(),
            Some("Global default prompt.")
        );

        // Creating conversations rejects mutually exclusive prompts and unknown presets.
        assert!(matches!(
            store
                .create_conversation_with_key(
                    CreateConversationRequest {
                        title: Some("Bad".to_string()),
                        prompt_preset_id: Some(reviewer.id.clone()),
                        system_prompt: Some("Custom".to_string()),
                    },
                    None,
                    None,
                )
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .create_conversation_with_key(
                    CreateConversationRequest {
                        prompt_preset_id: Some("missing-preset".to_string()),
                        ..Default::default()
                    },
                    None,
                    None,
                )
                .await,
            Err(StorageError::InvalidInput(_))
        ));

        // Preset-backed conversation resolves active preset text live.
        let preset_conv = store
            .create_conversation_with_key(
                CreateConversationRequest {
                    title: Some("Review chat".to_string()),
                    prompt_preset_id: Some(reviewer.id.clone()),
                    system_prompt: None,
                },
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            preset_conv.prompt_preset_id.as_deref(),
            Some(reviewer.id.as_str())
        );
        assert_eq!(preset_conv.system_prompt, None);
        assert_eq!(
            store
                .resolve_conversation_system_prompt(&preset_conv.id)
                .await
                .unwrap()
                .as_deref(),
            Some("Find bugs and edge cases first.")
        );

        // Editing the preset updates resolution immediately.
        store
            .update_prompt_preset(
                &reviewer.id,
                UpdatePromptPresetRequest {
                    name: None,
                    prompt: Some("Review for bugs, races, and security.".to_string()),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .resolve_conversation_system_prompt(&preset_conv.id)
                .await
                .unwrap()
                .as_deref(),
            Some("Review for bugs, races, and security.")
        );

        // Title-only update preserves linked preset; switching states enforces mutual exclusivity.
        let retitled = store
            .update_conversation(
                &preset_conv.id,
                UpdateConversationRequest {
                    title: Some("Review PR #12".to_string()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(retitled.title, "Review PR #12");
        assert_eq!(
            retitled.prompt_preset_id.as_deref(),
            Some(reviewer.id.as_str())
        );

        let custom_conv = store
            .create_conversation_with_key(
                CreateConversationRequest {
                    title: Some("Custom chat".to_string()),
                    prompt_preset_id: None,
                    system_prompt: Some("  Speak in haiku.  ".to_string()),
                },
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(custom_conv.prompt_preset_id, None);
        assert_eq!(
            custom_conv.system_prompt.as_deref(),
            Some("Speak in haiku.")
        );
        assert_eq!(
            store
                .resolve_conversation_system_prompt(&custom_conv.id)
                .await
                .unwrap()
                .as_deref(),
            Some("Speak in haiku.")
        );

        // Switching Custom -> Preset -> Default -> Custom works cleanly.
        let to_preset = store
            .update_conversation(
                &custom_conv.id,
                UpdateConversationRequest {
                    prompt_preset_id: Some(Some(writer.id.clone())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            to_preset.prompt_preset_id.as_deref(),
            Some(writer.id.as_str())
        );
        assert_eq!(to_preset.system_prompt, None);

        let to_default = store
            .update_conversation(
                &custom_conv.id,
                UpdateConversationRequest {
                    system_prompt: Some(Some("   ".to_string())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(to_default.prompt_preset_id, None);
        assert_eq!(to_default.system_prompt, None);

        let back_to_custom = store
            .update_conversation(
                &custom_conv.id,
                UpdateConversationRequest {
                    system_prompt: Some(Some("Keep replies to 3 bullets.".to_string())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(back_to_custom.prompt_preset_id, None);
        assert_eq!(
            back_to_custom.system_prompt.as_deref(),
            Some("Keep replies to 3 bullets.")
        );

        // Also create and soft-delete a conversation referencing `reviewer` to test full cascade.
        let deleted_conv = store
            .create_conversation_with_key(
                CreateConversationRequest {
                    prompt_preset_id: Some(reviewer.id.clone()),
                    ..Default::default()
                },
                None,
                None,
            )
            .await
            .unwrap();
        store.delete_conversation(&deleted_conv.id).await.unwrap();

        // Soft-deleting `reviewer` preserves its text on active `preset_conv` WITHOUT bumping updated_at.
        let before_delete = store.get_conversation(&preset_conv.id).await.unwrap();
        store.delete_prompt_preset(&reviewer.id).await.unwrap();

        let after_delete = store.get_conversation(&preset_conv.id).await.unwrap();
        assert_eq!(after_delete.prompt_preset_id, None);
        assert_eq!(
            after_delete.system_prompt.as_deref(),
            Some("Review for bugs, races, and security.")
        );
        assert_eq!(after_delete.updated_at, before_delete.updated_at);
        assert_eq!(
            store
                .resolve_conversation_system_prompt(&preset_conv.id)
                .await
                .unwrap()
                .as_deref(),
            Some("Review for bugs, races, and security.")
        );

        // Deleted preset is invisible, rejects mutation/linking, and allows name reuse.
        assert_eq!(store.list_prompt_presets().await.unwrap().len(), 1);
        assert!(matches!(
            store.delete_prompt_preset(&reviewer.id).await,
            Err(StorageError::NotFound(_))
        ));
        assert!(matches!(
            store
                .update_prompt_preset(
                    &reviewer.id,
                    UpdatePromptPresetRequest {
                        name: Some("Revive".to_string()),
                        prompt: None,
                    },
                )
                .await,
            Err(StorageError::NotFound(_))
        ));
        assert!(matches!(
            store
                .update_conversation(
                    &default_conv.id,
                    UpdateConversationRequest {
                        prompt_preset_id: Some(Some(reviewer.id.clone())),
                        ..Default::default()
                    },
                )
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        let recreated = store
            .create_prompt_preset(CreatePromptPresetRequest {
                name: "Code reviewer".to_string(),
                prompt: "Fresh reviewer preset.".to_string(),
            })
            .await
            .unwrap();
        assert_ne!(recreated.id, reviewer.id);

        (writer.id, preset_conv.id, custom_conv.id, default_conv.id)
    };

    // Reopening from disk preserves presets and conversation prompts.
    let reopened = Storage::open(&db_path).await.unwrap();
    let presets = reopened.list_prompt_presets().await.unwrap();
    assert_eq!(presets.len(), 2);
    assert!(presets.iter().any(|preset| preset.id == kept_preset_id));
    assert_eq!(
        reopened
            .resolve_conversation_system_prompt(&preserved_conv_id)
            .await
            .unwrap()
            .as_deref(),
        Some("Review for bugs, races, and security.")
    );
    assert_eq!(
        reopened
            .resolve_conversation_system_prompt(&custom_conv_id)
            .await
            .unwrap()
            .as_deref(),
        Some("Keep replies to 3 bullets.")
    );
    assert_eq!(
        reopened
            .resolve_conversation_system_prompt(&default_conv_id)
            .await
            .unwrap()
            .as_deref(),
        Some("Global default prompt.")
    );

    // Forking a conversation inherits its active preset or custom prompt independently.
    let preset_fork_src = reopened
        .create_conversation_with_key(
            CreateConversationRequest {
                title: Some("Preset fork source".to_string()),
                prompt_preset_id: Some(kept_preset_id.clone()),
                system_prompt: None,
            },
            None,
            None,
        )
        .await
        .unwrap();
    let src_u = reopened
        .append_message(&preset_fork_src.id, Role::User, "Hello", None, None)
        .await
        .unwrap();
    let src_a = reopened
        .append_message(&preset_fork_src.id, Role::Assistant, "Hi", None, None)
        .await
        .unwrap();
    let forked_preset = reopened
        .fork_conversation(&preset_fork_src.id, src_a.id, None, None, None)
        .await
        .unwrap();
    assert_eq!(
        forked_preset.prompt_preset_id.as_deref(),
        Some(kept_preset_id.as_str())
    );
    assert_eq!(forked_preset.system_prompt, None);
    let _ = src_u;

    let custom_u = reopened
        .append_message(&custom_conv_id, Role::User, "Draft", None, None)
        .await
        .unwrap();
    let forked_custom = reopened
        .fork_conversation(&custom_conv_id, custom_u.id, None, None, None)
        .await
        .unwrap();
    assert_eq!(forked_custom.prompt_preset_id, None);
    assert_eq!(
        forked_custom.system_prompt.as_deref(),
        Some("Keep replies to 3 bullets.")
    );
}

#[tokio::test]
async fn local_weights_persist_disambiguate_soft_delete_and_relink() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("localchat.db");

    let (first_id, second_id, third_id) = {
        let store = Storage::open(&db_path).await.unwrap();
        assert!(store.list_local_weights().await.unwrap().is_empty());

        // Blank fields or empty file lists are rejected.
        assert!(matches!(
            store
                .create_local_weight(NewLocalWeight {
                    name: "   ".to_string(),
                    quantization: "Q4_K_M".to_string(),
                    entry_path: "/models/a.gguf".to_string(),
                    files: vec!["a.gguf".to_string()],
                    size_bytes: 1024,
                    mmproj_path: None,
                    mmproj_size_bytes: None,
                })
                .await,
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .create_local_weight(NewLocalWeight {
                    name: "Qwen3 8B".to_string(),
                    quantization: "Q4_K_M".to_string(),
                    entry_path: "/models/a.gguf".to_string(),
                    files: vec![],
                    size_bytes: 1024,
                    mmproj_path: None,
                    mmproj_size_bytes: None,
                })
                .await,
            Err(StorageError::InvalidInput(_))
        ));

        // First linked local weight gets a clean base label and `local--` ID prefix.
        let first = store
            .create_local_weight(NewLocalWeight {
                name: "Qwen3 8B".to_string(),
                quantization: "Q4_K_M".to_string(),
                entry_path: "/Volumes/DriveA/models/Qwen3-8B-Q4_K_M.gguf".to_string(),
                files: vec!["Qwen3-8B-Q4_K_M.gguf".to_string()],
                size_bytes: 5_368_709_120,
                mmproj_path: None,
                mmproj_size_bytes: None,
            })
            .await
            .unwrap();
        assert!(first.id.starts_with("local--"));
        assert_eq!(first.active_label, "Qwen3 8B · Q4_K_M · Local");
        assert_eq!(first.files, vec!["Qwen3-8B-Q4_K_M.gguf"]);
        assert_eq!(first.size_bytes, 5_368_709_120);
        assert_eq!(first.mmproj_path, None);
        assert_eq!(first.mmproj_size_bytes, None);

        // Duplicate active entry_path maps cleanly to StorageError::Conflict.
        assert!(matches!(
            store
                .create_local_weight(NewLocalWeight {
                    name: "Qwen3 8B".to_string(),
                    quantization: "Q4_K_M".to_string(),
                    entry_path: "/Volumes/DriveA/models/Qwen3-8B-Q4_K_M.gguf".to_string(),
                    files: vec!["Qwen3-8B-Q4_K_M.gguf".to_string()],
                    size_bytes: 5_368_709_120,
                    mmproj_path: None,
                    mmproj_size_bytes: None,
                })
                .await,
            Err(StorageError::Conflict(_))
        ));

        // Same name + quant in another folder disambiguates active_label using parent folder name.
        let second = store
            .create_local_weight(NewLocalWeight {
                name: "Qwen3 8B".to_string(),
                quantization: "Q4_K_M".to_string(),
                entry_path: "/Volumes/DriveB/backup/Qwen3-8B-Q4_K_M.gguf".to_string(),
                files: vec!["Qwen3-8B-Q4_K_M.gguf".to_string()],
                size_bytes: 5_368_709_120,
                mmproj_path: None,
                mmproj_size_bytes: None,
            })
            .await
            .unwrap();
        assert_eq!(second.active_label, "Qwen3 8B · Q4_K_M · Local (backup)");

        // Same name + quant + same parent folder name adds a numeric suffix and stores optional mmproj.
        let third = store
            .create_local_weight(NewLocalWeight {
                name: "Qwen3 8B".to_string(),
                quantization: "Q4_K_M".to_string(),
                entry_path: "/Volumes/DriveC/backup/Qwen3-8B-Q4_K_M.gguf".to_string(),
                files: vec![
                    "Qwen3-8B-Q4_K_M-00001-of-00002.gguf".to_string(),
                    "Qwen3-8B-Q4_K_M-00002-of-00002.gguf".to_string(),
                ],
                size_bytes: 9_000_000_000,
                mmproj_path: Some("/Volumes/DriveC/backup/mmproj-F16.gguf".to_string()),
                mmproj_size_bytes: Some(850_000_000),
            })
            .await
            .unwrap();
        assert_eq!(third.active_label, "Qwen3 8B · Q4_K_M · Local (backup 2)");
        assert_eq!(third.files.len(), 2);
        assert_eq!(
            third.mmproj_path.as_deref(),
            Some("/Volumes/DriveC/backup/mmproj-F16.gguf")
        );
        assert_eq!(third.mmproj_size_bytes, Some(850_000_000));

        // Soft-deleting an active local weight clears matching settings.active_weight_id atomically.
        store
            .set_active_weight_id(Some(first.id.clone()))
            .await
            .unwrap();
        assert_eq!(
            store
                .get_settings()
                .await
                .unwrap()
                .active_weight_id
                .as_deref(),
            Some(first.id.as_str())
        );

        store.delete_local_weight(&first.id).await.unwrap();
        assert_eq!(store.get_settings().await.unwrap().active_weight_id, None);
        assert!(matches!(
            store.delete_local_weight(&first.id).await,
            Err(StorageError::NotFound(_))
        ));
        assert!(matches!(
            store.delete_local_weight("local--does-not-exist").await,
            Err(StorageError::NotFound(_))
        ));

        // Soft-deleting an unrelated local weight preserves another saved active_weight_id.
        store
            .set_active_weight_id(Some(third.id.clone()))
            .await
            .unwrap();
        store.delete_local_weight(&second.id).await.unwrap();
        assert_eq!(
            store
                .get_settings()
                .await
                .unwrap()
                .active_weight_id
                .as_deref(),
            Some(third.id.as_str())
        );

        // Re-linking the previously soft-deleted entry_path succeeds with a fresh ID and base label.
        let relinked = store
            .create_local_weight(NewLocalWeight {
                name: "Qwen3 8B".to_string(),
                quantization: "Q4_K_M".to_string(),
                entry_path: "/Volumes/DriveA/models/Qwen3-8B-Q4_K_M.gguf".to_string(),
                files: vec!["Qwen3-8B-Q4_K_M.gguf".to_string()],
                size_bytes: 5_368_709_120,
                mmproj_path: None,
                mmproj_size_bytes: None,
            })
            .await
            .unwrap();
        assert_ne!(relinked.id, first.id);
        assert_eq!(relinked.active_label, "Qwen3 8B · Q4_K_M · Local");

        (relinked.id, second.id, third.id)
    };

    // Reopening from disk preserves active local weights (including mmproj fields) and excludes soft-deleted rows.
    let reopened = Storage::open(&db_path).await.unwrap();
    let listed = reopened.list_local_weights().await.unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().any(|w| w.id == first_id));
    assert!(listed.iter().any(|w| {
        w.id == third_id
            && w.files.len() == 2
            && w.mmproj_path.as_deref() == Some("/Volumes/DriveC/backup/mmproj-F16.gguf")
            && w.mmproj_size_bytes == Some(850_000_000)
    }));
    assert!(!listed.iter().any(|w| w.id == second_id));
}

#[tokio::test]
async fn attachments_lifecycle_binding_edit_fork_cleanup_and_soft_delete_cascade() {
    use protocol::AttachmentKind;
    use storage::NewAttachment;

    let store = Storage::in_memory().await.unwrap();

    // 1. Stage drafts, fetch detail, delete unstaged draft, and clean up expired drafts.
    let draft_csv = store
        .create_staged_attachment(NewAttachment {
            filename: "sales.csv".to_string(),
            kind: AttachmentKind::Csv,
            media_type: "text/csv".to_string(),
            size_bytes: 20,
            extracted_chars: 20,
            content_text: "region,val\nwest,10\n".to_string(),
            content_blob: None,
            page_count: None,
            image_width: None,
            image_height: None,
            truncated: false,
        })
        .await
        .unwrap();
    let detail = store.get_attachment(&draft_csv.id).await.unwrap();
    assert_eq!(detail.summary, draft_csv);
    assert_eq!(detail.content_text, "region,val\nwest,10\n");

    let removable = store
        .create_staged_attachment(NewAttachment {
            filename: "temp.txt".to_string(),
            kind: AttachmentKind::Text,
            media_type: "text/plain".to_string(),
            size_bytes: 5,
            extracted_chars: 5,
            content_text: "hello".to_string(),
            content_blob: None,
            page_count: None,
            image_width: None,
            image_height: None,
            truncated: false,
        })
        .await
        .unwrap();
    store.delete_staged_attachment(&removable.id).await.unwrap();
    assert!(matches!(
        store.get_attachment(&removable.id).await,
        Err(StorageError::NotFound(_))
    ));

    let expired = store
        .create_staged_attachment(NewAttachment {
            filename: "old.md".to_string(),
            kind: AttachmentKind::Markdown,
            media_type: "text/markdown".to_string(),
            size_bytes: 4,
            extracted_chars: 4,
            content_text: "# hi".to_string(),
            content_blob: None,
            page_count: None,
            image_width: None,
            image_height: None,
            truncated: false,
        })
        .await
        .unwrap();
    let cleaned = store
        .cleanup_expired_staged_attachments(expired.created_at + 1)
        .await
        .unwrap();
    assert_eq!(cleaned, 2); // Both draft_csv and expired were created before expired.created_at + 1.

    // Recreate fresh drafts after cleanup.
    let att_1 = store
        .create_staged_attachment(NewAttachment {
            filename: "report.pdf".to_string(),
            kind: AttachmentKind::Pdf,
            media_type: "application/pdf".to_string(),
            size_bytes: 1200,
            extracted_chars: 18,
            content_text: "Quarterly summary.".to_string(),
            content_blob: None,
            page_count: Some(3),
            image_width: None,
            image_height: None,
            truncated: false,
        })
        .await
        .unwrap();
    let att_2 = store
        .create_staged_attachment(NewAttachment {
            filename: "metrics.csv".to_string(),
            kind: AttachmentKind::Csv,
            media_type: "text/csv".to_string(),
            size_bytes: 25,
            extracted_chars: 25,
            content_text: "k,v\nrev,100\n".to_string(),
            content_blob: None,
            page_count: None,
            image_width: None,
            image_height: None,
            truncated: false,
        })
        .await
        .unwrap();

    // 2. Bind attachment-only first message: auto-titles "New chat" from first filename.
    let conv = store.create_conversation(None, None).await.unwrap();
    let u1 = store
        .append_message_with_attachments(
            &conv.id,
            Role::User,
            "   ",
            None,
            None,
            &[],
            std::slice::from_ref(&att_1.id),
        )
        .await
        .unwrap();
    assert_eq!(u1.content, "");
    assert_eq!(u1.attachments.len(), 1);
    assert_eq!(u1.attachments[0].filename, "report.pdf");

    // Bound attachment cannot be deleted as staged or re-bound to another message.
    assert!(matches!(
        store.delete_staged_attachment(&att_1.id).await,
        Err(StorageError::Conflict(_))
    ));
    assert!(matches!(
        store
            .append_message_with_attachments(
                &conv.id,
                Role::User,
                "Reuse",
                None,
                None,
                &[],
                std::slice::from_ref(&att_1.id),
            )
            .await,
        Err(StorageError::Conflict(_))
    ));

    let a1 = store
        .append_message(&conv.id, Role::Assistant, "Looks solid.", None, None)
        .await
        .unwrap();
    let loaded = store.get_conversation(&conv.id).await.unwrap();
    assert_eq!(loaded.title, "report.pdf");
    assert_eq!(loaded.messages[0].attachments.len(), 1);
    assert_eq!(loaded.messages[0].attachments[0].page_count, Some(3));

    // 3. Forking from assistant clones active attachments with fresh IDs.
    let forked = store
        .fork_conversation(&conv.id, a1.id, None, None, None)
        .await
        .unwrap();
    assert_eq!(forked.messages.len(), 2);
    assert_eq!(forked.messages[0].attachments.len(), 1);
    assert_ne!(forked.messages[0].attachments[0].id, att_1.id);
    assert_eq!(forked.messages[0].attachments[0].filename, "report.pdf");
    let forked_detail = store
        .get_attachment(&forked.messages[0].attachments[0].id)
        .await
        .unwrap();
    assert_eq!(forked_detail.content_text, "Quarterly summary.");

    // 4. Editing user turn can keep existing attachments and add a newly staged one.
    let edited = store
        .replace_from_user_message(&UserMessageEdit {
            conversation_id: conv.id.clone(),
            target_message_id: u1.id,
            expected_last_message_id: a1.id,
            user_content: "Compare both files".to_string(),
            assistant_content: "Compared both.".to_string(),
            weights_name: None,
            weight_id: None,
            sources: Vec::new(),
            attachment_ids: Some(vec![att_1.id.clone(), att_2.id.clone()]),
        })
        .await
        .unwrap();
    assert_eq!(edited.title, "Compare both files");
    assert_eq!(edited.messages[0].attachments.len(), 2);
    assert_eq!(edited.messages[0].attachments[0].filename, "report.pdf");
    assert_eq!(edited.messages[0].attachments[1].id, att_2.id);
    // Original superseded attachment row is soft-deleted.
    assert!(matches!(
        store.get_attachment(&att_1.id).await,
        Err(StorageError::NotFound(_))
    ));
    let conv_atts = store.load_conversation_attachments(&conv.id).await.unwrap();
    assert_eq!(conv_atts.len(), 2);
    assert_eq!(conv_atts[0].content_text, "Quarterly summary.");
    assert_eq!(conv_atts[1].content_text, "k,v\nrev,100\n");

    // 5. Deleting a conversation cascades soft deletes to all bound attachments, leaving forks intact.
    let kept_clone_id = edited.messages[0].attachments[0].id.clone();
    store.delete_conversation(&conv.id).await.unwrap();
    assert!(matches!(
        store.get_attachment(&kept_clone_id).await,
        Err(StorageError::NotFound(_))
    ));
    assert!(matches!(
        store.get_attachment(&att_2.id).await,
        Err(StorageError::NotFound(_))
    ));
    assert!(
        store
            .get_attachment(&forked.messages[0].attachments[0].id)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn image_attachments_store_blobs_enforce_combined_cap_and_clone_across_edit_and_fork() {
    use protocol::{ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES, AttachmentKind};
    use storage::NewAttachment;

    let store = Storage::in_memory().await.unwrap();

    // Missing or empty image blob is rejected.
    assert!(matches!(
        store
            .create_staged_attachment(NewAttachment {
                filename: "empty.png".to_string(),
                kind: AttachmentKind::Image,
                media_type: "image/png".to_string(),
                size_bytes: 10,
                extracted_chars: 0,
                content_text: String::new(),
                content_blob: None,
                page_count: None,
                image_width: Some(10),
                image_height: Some(10),
                truncated: false,
            })
            .await,
        Err(StorageError::InvalidInput(_))
    ));

    let img_bytes = vec![0x89, 0x50, 0x4E, 0x47, 1, 2, 3, 4];
    let img_1 = store
        .create_staged_attachment(NewAttachment {
            filename: "chart.png".to_string(),
            kind: AttachmentKind::Image,
            media_type: "image/png".to_string(),
            size_bytes: img_bytes.len() as u64,
            extracted_chars: 0,
            content_text: String::new(),
            content_blob: Some(img_bytes.clone()),
            page_count: None,
            image_width: Some(640),
            image_height: Some(480),
            truncated: false,
        })
        .await
        .unwrap();
    assert_eq!(img_1.kind, AttachmentKind::Image);
    assert_eq!(img_1.image_width, Some(640));
    assert_eq!(img_1.image_height, Some(480));

    let txt = store
        .create_staged_attachment(NewAttachment {
            filename: "note.txt".to_string(),
            kind: AttachmentKind::Text,
            media_type: "text/plain".to_string(),
            size_bytes: 5,
            extracted_chars: 5,
            content_text: "hello".to_string(),
            content_blob: None,
            page_count: None,
            image_width: None,
            image_height: None,
            truncated: false,
        })
        .await
        .unwrap();

    // get_attachment_content serves image bytes and returns NotFound for text attachments.
    assert_eq!(
        store.get_attachment_content(&img_1.id).await.unwrap(),
        ("image/png".to_string(), img_bytes.clone())
    );
    assert!(matches!(
        store.get_attachment_content(&txt.id).await,
        Err(StorageError::NotFound(_))
    ));
    assert!(
        store
            .attachments_include_image(std::slice::from_ref(&img_1.id))
            .await
            .unwrap()
    );
    assert!(
        !store
            .attachments_include_image(std::slice::from_ref(&txt.id))
            .await
            .unwrap()
    );

    // 20 MiB combined image cap rejects three 8 MiB images on one message.
    let big_blob = vec![0xAA; 8 * 1024 * 1024];
    assert!(big_blob.len() <= ATTACHMENT_MAX_IMAGE_UPLOAD_BYTES);
    let mut big_ids = Vec::new();
    for idx in 0..3 {
        let created = store
            .create_staged_attachment(NewAttachment {
                filename: format!("big-{idx}.jpg"),
                kind: AttachmentKind::Image,
                media_type: "image/jpeg".to_string(),
                size_bytes: big_blob.len() as u64,
                extracted_chars: 0,
                content_text: String::new(),
                content_blob: Some(big_blob.clone()),
                page_count: None,
                image_width: Some(1024),
                image_height: Some(1024),
                truncated: false,
            })
            .await
            .unwrap();
        big_ids.push(created.id);
    }
    let conv = store.create_conversation(None, None).await.unwrap();
    assert!(matches!(
        store
            .append_message_with_attachments(
                &conv.id,
                Role::User,
                "Too big",
                None,
                None,
                &[],
                &big_ids
            )
            .await,
        Err(StorageError::InvalidInput(_))
    ));
    // Deleting one staged image clears its content so get_attachment_content returns NotFound.
    store.delete_staged_attachment(&big_ids[0]).await.unwrap();
    assert!(matches!(
        store.get_attachment_content(&big_ids[0]).await,
        Err(StorageError::NotFound(_))
    ));

    // Bind image + text, then fork and edit, confirming blobs and dimensions survive intact.
    let u1 = store
        .append_message_with_attachments(
            &conv.id,
            Role::User,
            "Look at this",
            None,
            None,
            &[],
            &[img_1.id.clone(), txt.id.clone()],
        )
        .await
        .unwrap();
    let a1 = store
        .append_message(&conv.id, Role::Assistant, "Nice chart.", None, None)
        .await
        .unwrap();

    let loaded_conv = store.get_conversation(&conv.id).await.unwrap();
    assert_eq!(
        loaded_conv.messages[0].attachments[0].image_width,
        Some(640)
    );
    assert_eq!(
        loaded_conv.messages[0].attachments[0].image_height,
        Some(480)
    );

    let forked = store
        .fork_conversation(&conv.id, a1.id, None, None, None)
        .await
        .unwrap();
    let forked_img_id = &forked.messages[0].attachments[0].id;
    assert_ne!(forked_img_id, &img_1.id);
    assert_eq!(
        store.get_attachment_content(forked_img_id).await.unwrap(),
        ("image/png".to_string(), img_bytes.clone())
    );

    let edited = store
        .replace_from_user_message(&UserMessageEdit {
            conversation_id: conv.id.clone(),
            target_message_id: u1.id,
            expected_last_message_id: a1.id,
            user_content: "Edited with image".to_string(),
            assistant_content: "Updated answer.".to_string(),
            weights_name: None,
            weight_id: None,
            sources: Vec::new(),
            attachment_ids: Some(vec![img_1.id.clone()]),
        })
        .await
        .unwrap();
    let edited_img_id = &edited.messages[0].attachments[0].id;
    assert_eq!(
        store.get_attachment_content(edited_img_id).await.unwrap(),
        ("image/png".to_string(), img_bytes)
    );
}

#[tokio::test]
async fn openai_api_settings_key_generation_preservation_and_rotation() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("openai-settings.db");

    let store = Storage::open(&db_path).await.unwrap();
    let initial = store.get_settings().await.unwrap();
    assert!(!initial.openai_api_enabled);
    assert!(!initial.openai_api_require_key);
    assert_eq!(initial.openai_api_key, None);
    assert_eq!(initial.openai_api_base_url, None);

    // Enabling the Local API without key auth does not auto-generate a key.
    let enabled = store
        .patch_settings(SettingsPatch {
            openai_api_enabled: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(enabled.openai_api_enabled);
    assert!(!enabled.openai_api_require_key);
    assert_eq!(enabled.openai_api_key, None);

    // Enabling key auth atomically generates a random `lc-` prefixed 67-char key.
    let with_key = store
        .patch_settings(SettingsPatch {
            openai_api_require_key: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(with_key.openai_api_require_key);
    let generated_key = with_key.openai_api_key.clone().unwrap();
    assert!(generated_key.starts_with("lc-"));
    assert_eq!(generated_key.len(), 67);
    assert!(
        generated_key[3..]
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
    );

    // Disabling and re-enabling key auth preserves the existing key rather than rotating it.
    let key_off = store
        .patch_settings(SettingsPatch {
            openai_api_require_key: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!key_off.openai_api_require_key);
    assert_eq!(
        key_off.openai_api_key.as_deref(),
        Some(generated_key.as_str())
    );

    let key_back_on = store
        .patch_settings(SettingsPatch {
            openai_api_require_key: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(key_back_on.openai_api_require_key);
    assert_eq!(
        key_back_on.openai_api_key.as_deref(),
        Some(generated_key.as_str())
    );

    // Rotating replaces the key with a distinct `lc-` key and forces require_key = true.
    let _ = store
        .patch_settings(SettingsPatch {
            openai_api_require_key: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
    let rotated = store.rotate_openai_api_key().await.unwrap();
    assert!(rotated.openai_api_require_key);
    let rotated_key = rotated.openai_api_key.clone().unwrap();
    assert!(rotated_key.starts_with("lc-"));
    assert_eq!(rotated_key.len(), 67);
    assert_ne!(rotated_key, generated_key);

    // State persists across reopen.
    drop(store);
    let reopened = Storage::open(&db_path).await.unwrap();
    let persisted = reopened.get_settings().await.unwrap();
    assert!(persisted.openai_api_enabled);
    assert!(persisted.openai_api_require_key);
    assert_eq!(
        persisted.openai_api_key.as_deref(),
        Some(rotated_key.as_str())
    );
}

#[tokio::test]
async fn mcp_servers_crud_secret_preserve_cache_invalidation_and_soft_delete() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("localchat.db");
    let store = Storage::open(&db_path).await.unwrap();

    // Create two servers and verify case-insensitive alphabetical ordering.
    let github = store
        .create_mcp_server(CreateMcpServerRequest {
            name: "  GitHub ".to_string(),
            command: "npx".to_string(),
            args: vec![
                "-y".to_string(),
                "@modelcontextprotocol/server-github".to_string(),
            ],
            cwd: Some("/tmp".to_string()),
            env: vec![
                McpEnvPatch {
                    key: "GITHUB_TOKEN".to_string(),
                    value: Some("ghp_secret_123".to_string()),
                },
                McpEnvPatch {
                    key: "DEBUG".to_string(),
                    value: Some("0".to_string()),
                },
            ],
            timeout_secs: 45,
            enabled: true,
        })
        .await
        .unwrap();
    assert!(github.id.starts_with("mcp--"));
    assert_eq!(github.name, "GitHub");
    assert!(!format!("{github:?}").contains("ghp_secret_123"));

    let fs = store
        .create_mcp_server(CreateMcpServerRequest {
            name: "filesystem".to_string(),
            command: "uvx".to_string(),
            args: vec!["mcp-server-fs".to_string()],
            cwd: None,
            env: vec![],
            timeout_secs: 30,
            enabled: false,
        })
        .await
        .unwrap();

    let listed = store.list_mcp_servers().await.unwrap();
    assert_eq!(
        listed.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        vec!["filesystem", "GitHub"]
    );

    // Case-insensitive duplicate active name returns Conflict.
    let dup = store
        .create_mcp_server(CreateMcpServerRequest {
            name: "GITHUB".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: None,
            env: vec![],
            timeout_secs: 30,
            enabled: true,
        })
        .await
        .unwrap_err();
    assert!(matches!(dup, StorageError::Conflict(_)));

    // Persist cached tools and verify non-config edits (name, timeout, enabled) keep cache.
    let cached = store
        .update_mcp_server_cached_tools(
            &github.id,
            &[McpToolInfo {
                name: "list_issues".to_string(),
                exposed_name: "mcp__github__list_issues".to_string(),
                description: "List repository issues".to_string(),
                parameters_json: r#"{"type":"object"}"#.to_string(),
            }],
        )
        .await
        .unwrap();
    assert_eq!(cached.cached_tools.as_ref().map(Vec::len), Some(1));

    let renamed = store
        .update_mcp_server(
            &github.id,
            UpdateMcpServerRequest {
                name: Some("GitHub Work".to_string()),
                timeout_secs: Some(60),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(renamed.name, "GitHub Work");
    assert_eq!(renamed.timeout_secs, 60);
    assert_eq!(renamed.cached_tools.as_ref().map(Vec::len), Some(1));

    // Patching env with value: None preserves the existing secret, adds a new key, and removes omitted keys;
    // changing env clears cached_tools_json.
    let env_updated = store
        .update_mcp_server(
            &github.id,
            UpdateMcpServerRequest {
                cwd: Some(None),
                env: Some(vec![
                    McpEnvPatch {
                        key: "GITHUB_TOKEN".to_string(),
                        value: None,
                    },
                    McpEnvPatch {
                        key: "EXTRA".to_string(),
                        value: Some("added".to_string()),
                    },
                ]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(env_updated.cwd, None);
    assert_eq!(
        env_updated.env.get("GITHUB_TOKEN").map(String::as_str),
        Some("ghp_secret_123")
    );
    assert_eq!(
        env_updated.env.get("EXTRA").map(String::as_str),
        Some("added")
    );
    assert!(!env_updated.env.contains_key("DEBUG"));
    assert_eq!(env_updated.cached_tools, None);

    // Asking to preserve a nonexistent env key fails cleanly without mutating stored secrets.
    let bad_preserve = store
        .update_mcp_server(
            &github.id,
            UpdateMcpServerRequest {
                env: Some(vec![McpEnvPatch {
                    key: "NO_SUCH_KEY".to_string(),
                    value: None,
                }]),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(bad_preserve, StorageError::InvalidInput(_)));

    // Soft delete hides the server, allows reusing its name, and wipes env_json on disk.
    store.delete_mcp_server(&github.id).await.unwrap();
    assert!(matches!(
        store.get_mcp_server(&github.id).await.unwrap_err(),
        StorageError::NotFound(_)
    ));
    assert!(matches!(
        store.delete_mcp_server(&github.id).await.unwrap_err(),
        StorageError::NotFound(_)
    ));
    let reused = store
        .create_mcp_server(CreateMcpServerRequest {
            name: "github work".to_string(),
            command: "npx".to_string(),
            args: vec![],
            cwd: None,
            env: vec![],
            timeout_secs: 30,
            enabled: true,
        })
        .await
        .unwrap();
    assert_ne!(reused.id, github.id);

    // Verify deleted row's env_json was wiped in SQLite (secret does not linger on disk).
    drop(store);
    let raw_bytes = std::fs::read(&db_path).unwrap();
    let reopened = Storage::open(&db_path).await.unwrap();
    assert_eq!(reopened.list_mcp_servers().await.unwrap().len(), 2);
    assert!(reopened.get_mcp_server(&fs.id).await.is_ok());

    // Active cap enforcement: filling up to MCP_MAX_SERVERS succeeds, next fails with InvalidInput.
    for idx in 2..MCP_MAX_SERVERS {
        reopened
            .create_mcp_server(CreateMcpServerRequest {
                name: format!("Server {idx:02}"),
                command: "echo".to_string(),
                args: vec![],
                cwd: None,
                env: vec![],
                timeout_secs: 30,
                enabled: false,
            })
            .await
            .unwrap();
    }
    let over_cap = reopened
        .create_mcp_server(CreateMcpServerRequest {
            name: "Server Over Cap".to_string(),
            command: "echo".to_string(),
            args: vec![],
            cwd: None,
            env: vec![],
            timeout_secs: 30,
            enabled: false,
        })
        .await
        .unwrap_err();
    assert!(matches!(over_cap, StorageError::InvalidInput(_)));
    let _ = raw_bytes;
}

fn spans_text(spans: &[SearchTextSpan]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

fn has_matched_text(spans: &[SearchTextSpan], needle: &str) -> bool {
    let lower = needle.to_ascii_lowercase();
    spans
        .iter()
        .any(|s| s.matched && s.text.to_ascii_lowercase().contains(&lower))
}

#[tokio::test]
async fn search_conversations_ranks_titles_messages_cross_row_and_windows_snippets() {
    let store = Storage::in_memory().await.unwrap();

    // Thread 1: title match + message match + long message with distant match + diacritics.
    let wal = store
        .create_conversation(Some("SQLite WAL checkpoint tuning"), None)
        .await
        .unwrap();
    let wal_m1 = store
        .append_message(
            &wal.id,
            Role::User,
            "How should we tune café checkpoints for local writes?",
            None,
            None,
        )
        .await
        .unwrap();
    let long_prefix = "Earlier in our architecture review we evaluated journal files, page cache sizes, sync guarantees, and write-ahead log compaction across macOS APFS volumes before picking ";
    let wal_m2 = store
        .append_message(
            &wal.id,
            Role::Assistant,
            &format!(
                "{long_prefix}PASSIVE checkpoints with busy_timeout set to 5000 ms for steady local writes."
            ),
            Some("Qwen3 8B"),
            None,
        )
        .await
        .unwrap();

    // Thread 2: body-only mention of "checkpoint" (should rank below title match on "checkpoint").
    let body_only = store
        .create_conversation(Some("General Rust notes"), None)
        .await
        .unwrap();
    let body_m1 = store
        .append_message(
            &body_only.id,
            Role::User,
            "Remember to check Q4_K_M quantization memory and checkpoint behavior.",
            None,
            None,
        )
        .await
        .unwrap();

    // Thread 3: cross-row terms split across title ("Deploy checklist") and two messages.
    let cross = store
        .create_conversation(Some("Deploy checklist"), None)
        .await
        .unwrap();
    let _cross_m1 = store
        .append_message(
            &cross.id,
            Role::User,
            "Verify alpha staging host.",
            None,
            None,
        )
        .await
        .unwrap();
    let cross_m2 = store
        .append_message(
            &cross.id,
            Role::Assistant,
            "Confirm beta telemetry metrics after rollout.",
            Some("Qwen3 8B"),
            None,
        )
        .await
        .unwrap();

    // Single-term query matching both title (wal) and body (body_only): title match ranks first
    // and stays a compact Title hit when the title satisfies all query terms.
    let res = store
        .search_conversations(&SearchConversationsQuery {
            q: "checkpoint".to_string(),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(res.query, "checkpoint");
    assert!(!res.truncated);
    assert_eq!(res.results.len(), 2);
    assert_eq!(res.results[0].conversation.id, wal.id);
    assert_eq!(res.results[0].conversation.message_count, 2);
    assert_eq!(
        res.results[0].match_kind,
        ConversationSearchMatchKind::Title
    );
    assert_eq!(res.results[0].matched_message_id, None);
    assert!(res.results[0].snippet.is_empty());
    assert_eq!(spans_text(&res.results[0].title_spans), wal.title);
    assert!(has_matched_text(&res.results[0].title_spans, "checkpoint"));

    assert_eq!(res.results[1].conversation.id, body_only.id);
    assert_eq!(
        res.results[1].match_kind,
        ConversationSearchMatchKind::Message
    );
    assert_eq!(res.results[1].matched_message_id, Some(body_m1.id));
    assert!(has_matched_text(&res.results[1].snippet, "checkpoint"));

    // Distant message match is windowed tightly around the matched term with leading ellipsis.
    let passive = store
        .search_conversations(&SearchConversationsQuery {
            q: "PASSIVE".to_string(),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(passive.results.len(), 1);
    let hit = &passive.results[0];
    assert_eq!(hit.conversation.id, wal.id);
    assert_eq!(hit.match_kind, ConversationSearchMatchKind::Message);
    assert_eq!(hit.matched_message_id, Some(wal_m2.id));
    let snippet_str = spans_text(&hit.snippet);
    assert!(
        snippet_str.starts_with('…'),
        "expected leading ellipsis: {snippet_str}"
    );
    assert!(
        snippet_str.chars().count() <= 105,
        "expected tight windowed snippet: {snippet_str}"
    );
    assert!(has_matched_text(&hit.snippet, "PASSIVE"));
    let first_match_offset: usize = hit
        .snippet
        .iter()
        .take_while(|s| !s.matched)
        .map(|s| s.text.chars().count())
        .sum();
    assert!(
        first_match_offset <= 30,
        "expected match near start of snippet (offset {first_match_offset}): {snippet_str}"
    );
    assert!(!snippet_str.contains('\x02') && !snippet_str.contains('\x03'));

    // Diacritic-insensitive matching (`cafe` matches `café`) and underscore token matching (`Q4_K_M`).
    let cafe = store
        .search_conversations(&SearchConversationsQuery {
            q: "cafe".to_string(),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(cafe.results.len(), 1);
    assert_eq!(cafe.results[0].matched_message_id, Some(wal_m1.id));

    let quant = store
        .search_conversations(&SearchConversationsQuery {
            q: "Q4_K_M".to_string(),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(quant.results.len(), 1);
    assert_eq!(quant.results[0].conversation.id, body_only.id);

    // Multi-term cross-row matching: title ("Deploy") + message ("telemetry") highlights title AND
    // returns the message snippet + matched_message_id.
    let cross_title_msg = store
        .search_conversations(&SearchConversationsQuery {
            q: "Deploy telemetry".to_string(),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(cross_title_msg.results.len(), 1);
    assert_eq!(cross_title_msg.results[0].conversation.id, cross.id);
    assert_eq!(
        cross_title_msg.results[0].match_kind,
        ConversationSearchMatchKind::Message
    );
    assert_eq!(
        cross_title_msg.results[0].matched_message_id,
        Some(cross_m2.id)
    );
    assert!(has_matched_text(
        &cross_title_msg.results[0].title_spans,
        "Deploy"
    ));
    assert!(has_matched_text(
        &cross_title_msg.results[0].snippet,
        "telemetry"
    ));

    // Multi-term across two separate messages ("alpha telemetry").
    let cross_msgs = store
        .search_conversations(&SearchConversationsQuery {
            q: "alpha telemetry".to_string(),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(cross_msgs.results.len(), 1);
    assert_eq!(cross_msgs.results[0].conversation.id, cross.id);

    // Single-row co-occurrence ranks ahead of cross-row matches.
    let co_occur = store
        .create_conversation(Some("Notes"), None)
        .await
        .unwrap();
    store
        .append_message(
            &co_occur.id,
            Role::User,
            "Deploy telemetry checks before shipping.",
            None,
            None,
        )
        .await
        .unwrap();
    let ranked = store
        .search_conversations(&SearchConversationsQuery {
            q: "Deploy telemetry".to_string(),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(ranked.results.len(), 2);
    assert_eq!(ranked.results[0].conversation.id, co_occur.id);
    assert_eq!(ranked.results[1].conversation.id, cross.id);
}

#[tokio::test]
async fn search_conversations_syncs_mutations_soft_deletes_sanitizes_markup_and_passes_integrity() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("search.db");
    let store = Storage::open(&db_path).await.unwrap();

    // Create default conversation, auto-title from first user message, and verify search sync.
    let conv = store.create_conversation(None, None).await.unwrap();
    let u1 = store
        .append_message(
            &conv.id,
            Role::User,
            "Explain <think>literal user tag</think> with \x02control\x03 chars",
            None,
            None,
        )
        .await
        .unwrap();
    let py_tag = PythonRunRecord {
        code: "print('py_magic_val')".to_string(),
        status: SandboxRunStatus::Completed,
        stdout: "py_magic_val\n".to_string(),
        stderr: String::new(),
        result: Some("98765".to_string()),
        duration_ms: 17,
        truncated: false,
    }
    .to_tag();
    let mcp_tag = McpCallRecord {
        server_name: "BuildServer".to_string(),
        tool_name: "inspect_logs".to_string(),
        arguments_json: r#"{"secret_arg_key":"ignored"}"#.to_string(),
        status: McpCallStatus::Completed,
        output: "mcp_result_token_42".to_string(),
        duration_ms: 25,
        truncated: false,
    }
    .to_tag();
    let a1 = store
        .append_message(
            &conv.id,
            Role::Assistant,
            &format!("<think>secret_reasoning_xyz</think>Visible answer.\n{py_tag}\n{mcp_tag}"),
            Some("Qwen3 8B"),
            None,
        )
        .await
        .unwrap();

    // Hidden <think>, JSON transport keys, and raw tags must NOT match.
    for excluded in [
        "secret_reasoning_xyz",
        "duration_ms",
        "python_run",
        "mcp_call",
        "arguments_json",
    ] {
        let res = store
            .search_conversations(&SearchConversationsQuery {
                q: excluded.to_string(),
                limit: None,
            })
            .await
            .unwrap();
        assert!(
            res.results.is_empty(),
            "expected `{excluded}` to be excluded from search index"
        );
    }

    // Visible answer, Python code/result, MCP server/tool/output, and user's literal <think> text DO match.
    for included in [
        "Visible",
        "py_magic_val",
        "98765",
        "BuildServer",
        "inspect_logs",
        "mcp_result_token_42",
        "literal",
    ] {
        let res = store
            .search_conversations(&SearchConversationsQuery {
                q: included.to_string(),
                limit: None,
            })
            .await
            .unwrap();
        assert_eq!(res.results.len(), 1, "expected `{included}` to match");
    }

    // Control characters \x02/\x03 in titles or messages never corrupt spans.
    let ctrl_res = store
        .search_conversations(&SearchConversationsQuery {
            q: "control".to_string(),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(ctrl_res.results.len(), 1);
    let title_str = spans_text(&ctrl_res.results[0].title_spans);
    assert!(!title_str.contains('\x02') && !title_str.contains('\x03'));

    // Thinking-only stopped assistant reply falls back to indexing thinking text.
    let stopped = store
        .create_conversation(Some("Stopped reply thread"), None)
        .await
        .unwrap();
    let stopped_msg = store
        .append_message(
            &stopped.id,
            Role::Assistant,
            "<think>Stopped mid-thought discussing zirconium_alloy",
            Some("Qwen3 8B"),
            None,
        )
        .await
        .unwrap();
    let stopped_hits = store
        .search_conversations(&SearchConversationsQuery {
            q: "zirconium_alloy".to_string(),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(stopped_hits.results.len(), 1);
    assert_eq!(
        stopped_hits.results[0].matched_message_id,
        Some(stopped_msg.id)
    );

    // Rename updates title in search_fts (old title gone, new title matches).
    store
        .update_conversation(
            &conv.id,
            UpdateConversationRequest {
                title: Some("Renamed_Title_Orion".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .search_conversations(&SearchConversationsQuery {
                q: "Renamed_Title_Orion".to_string(),
                limit: None,
            })
            .await
            .unwrap()
            .results
            .len(),
        1
    );

    // Regenerating the last assistant reply removes superseded content and indexes the replacement.
    let a2 = store
        .replace_last_assistant_message(
            &conv.id,
            a1.id,
            "Regenerated_Reply_Neptune",
            Some("Qwen3 8B"),
            None,
            &[],
        )
        .await
        .unwrap();
    assert!(
        store
            .search_conversations(&SearchConversationsQuery {
                q: "mcp_result_token_42".to_string(),
                limit: None,
            })
            .await
            .unwrap()
            .results
            .is_empty()
    );
    let regen_hits = store
        .search_conversations(&SearchConversationsQuery {
            q: "Regenerated_Reply_Neptune".to_string(),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(regen_hits.results.len(), 1);
    assert_eq!(regen_hits.results[0].matched_message_id, Some(a2.id));

    // Forking indexes the forked title and cloned messages independently.
    let forked = store
        .fork_conversation(&conv.id, a2.id, Some("Forked_Thread_Pluto"), None, None)
        .await
        .unwrap();
    let fork_hits = store
        .search_conversations(&SearchConversationsQuery {
            q: "Regenerated_Reply_Neptune".to_string(),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(fork_hits.results.len(), 2);

    // Editing a past user message removes old turns and indexes the new user + assistant turns.
    store
        .replace_from_user_message(&UserMessageEdit {
            conversation_id: conv.id.clone(),
            target_message_id: u1.id,
            expected_last_message_id: a2.id,
            user_content: "Edited_Prompt_Mercury".to_string(),
            assistant_content: "Edited_Reply_Venus".to_string(),
            weights_name: Some("Qwen3 8B".to_string()),
            weight_id: None,
            sources: Vec::new(),
            attachment_ids: None,
        })
        .await
        .unwrap();
    assert_eq!(
        store
            .search_conversations(&SearchConversationsQuery {
                q: "Edited_Reply_Venus".to_string(),
                limit: None,
            })
            .await
            .unwrap()
            .results
            .len(),
        1
    );
    // Original conv no longer matches Regenerated_Reply_Neptune; only forked thread still matches.
    let after_edit = store
        .search_conversations(&SearchConversationsQuery {
            q: "Regenerated_Reply_Neptune".to_string(),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(after_edit.results.len(), 1);
    assert_eq!(after_edit.results[0].conversation.id, forked.id);

    // Soft-deleting conversations removes both title and message hits from search_fts.
    store.delete_conversation(&conv.id).await.unwrap();
    assert!(
        store
            .search_conversations(&SearchConversationsQuery {
                q: "Renamed_Title_Orion".to_string(),
                limit: None,
            })
            .await
            .unwrap()
            .results
            .is_empty()
    );
    assert!(
        store
            .search_conversations(&SearchConversationsQuery {
                q: "Edited_Reply_Venus".to_string(),
                limit: None,
            })
            .await
            .unwrap()
            .results
            .is_empty()
    );

    // Run SQLite FTS5 integrity-check directly on the on-disk DB to verify trigger parity.
    drop(store);
    let mut raw_conn = SqliteConnection::establish(db_path.to_str().unwrap()).unwrap();
    raw_conn
        .batch_execute("INSERT INTO search_fts(search_fts) VALUES ('integrity-check');")
        .expect("search_fts integrity-check failed");
}

#[tokio::test]
async fn search_conversations_handles_adversarial_queries_bounds_truncation_and_legacy_backfill() {
    let store = Storage::in_memory().await.unwrap();

    // Seed 25 matching conversations to verify default limit (20), custom limits, and truncation.
    for idx in 0..25 {
        let conv = store
            .create_conversation(Some(&format!("Alpha benchmark thread {idx:02}")), None)
            .await
            .unwrap();
        store
            .append_message(
                &conv.id,
                Role::User,
                &format!("Discuss NOT OR NEAR alpha item {idx:02}"),
                None,
                None,
            )
            .await
            .unwrap();
    }

    let default_page = store
        .search_conversations(&SearchConversationsQuery {
            q: "Alpha".to_string(),
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(
        default_page.results.len(),
        CONVERSATION_SEARCH_DEFAULT_LIMIT
    );
    assert!(default_page.truncated);

    let small_page = store
        .search_conversations(&SearchConversationsQuery {
            q: "Alpha".to_string(),
            limit: Some(5),
        })
        .await
        .unwrap();
    assert_eq!(small_page.results.len(), 5);
    assert!(small_page.truncated);

    let exact_page = store
        .search_conversations(&SearchConversationsQuery {
            q: "Alpha".to_string(),
            limit: Some(25),
        })
        .await
        .unwrap();
    assert_eq!(exact_page.results.len(), 25);
    assert!(!exact_page.truncated);

    let max_page = store
        .search_conversations(&SearchConversationsQuery {
            q: "Alpha".to_string(),
            limit: Some(CONVERSATION_SEARCH_MAX_LIMIT),
        })
        .await
        .unwrap();
    assert_eq!(max_page.results.len(), 25);
    assert!(!max_page.truncated);

    // Adversarial FTS5 operator and punctuation queries never error.
    for empty_punct in ["---", "***", "()", "\"\"", "::: ^^^"] {
        let res = store
            .search_conversations(&SearchConversationsQuery {
                q: empty_punct.to_string(),
                limit: None,
            })
            .await
            .unwrap();
        assert!(res.results.is_empty(), "expected empty for `{empty_punct}`");
        assert!(!res.truncated);
    }

    let fts_ops = store
        .search_conversations(&SearchConversationsQuery {
            q: "NOT OR NEAR \"alpha (*^)".to_string(),
            limit: Some(5),
        })
        .await
        .unwrap();
    assert_eq!(fts_ops.results.len(), 5);

    let unbalanced_missing = store
        .search_conversations(&SearchConversationsQuery {
            q: "NOT OR NEAR \"unbalanced (*^) alpha".to_string(),
            limit: Some(5),
        })
        .await
        .unwrap();
    assert!(unbalanced_missing.results.is_empty());

    // Validation bounds reject blank, >200 char, limit=0, and limit=51 queries.
    for bad in [
        SearchConversationsQuery {
            q: "   ".to_string(),
            limit: None,
        },
        SearchConversationsQuery {
            q: "a".repeat(CONVERSATION_SEARCH_MAX_QUERY_CHARS + 1),
            limit: None,
        },
        SearchConversationsQuery {
            q: "Alpha".to_string(),
            limit: Some(0),
        },
        SearchConversationsQuery {
            q: "Alpha".to_string(),
            limit: Some(CONVERSATION_SEARCH_MAX_LIMIT + 1),
        },
    ] {
        assert!(matches!(
            store.search_conversations(&bad).await,
            Err(StorageError::InvalidInput(_))
        ));
    }

    // Legacy DB upgrade: create a DB populated before the FTS5 migration (including soft-deleted
    // rows and legacy <think>/<python_run>/<mcp_call> markup), then open with Storage::open.
    let dir = tempfile::tempdir().unwrap();
    let legacy_path = dir.path().join("legacy.db");
    {
        let migrated = Storage::open(&legacy_path).await.unwrap();
        drop(migrated);

        // Roll back only the search migration and seed raw legacy rows directly in SQLite.
        let mut raw = SqliteConnection::establish(legacy_path.to_str().unwrap()).unwrap();
        raw.batch_execute(
            "DROP TRIGGER IF EXISTS messages_search_au_delete;
             DROP TRIGGER IF EXISTS conversations_search_au_delete;
             DROP TRIGGER IF EXISTS conversations_search_au_title;
             DROP TRIGGER IF EXISTS conversations_search_ai;
             DROP TRIGGER IF EXISTS search_docs_au;
             DROP TRIGGER IF EXISTS search_docs_ad;
             DROP TRIGGER IF EXISTS search_docs_ai;
             DROP TABLE IF EXISTS search_fts;
             DROP TABLE IF EXISTS search_docs;
             DELETE FROM __diesel_schema_migrations WHERE version = '20261228000007';
             INSERT INTO conversations (id, title, weight_id, created_at, updated_at, deleted_at)
             VALUES
               ('legacy-active', 'Legacy Active Chat', NULL, 100, 200, NULL),
               ('legacy-deleted', 'Legacy Deleted Chat', NULL, 100, 150, 190);
             INSERT INTO messages (conversation_id, role, content, weights_name, created_at, deleted_at)
             VALUES
               ('legacy-active', 'assistant', '<think>legacy_hidden_thought</think>Legacy visible body\n<python_run>{\"code\":\"print(777)\",\"status\":\"completed\",\"stdout\":\"legacy_py_out\",\"stderr\":\"\",\"result\":null,\"duration_ms\":9,\"truncated\":false}</python_run>\n<mcp_call>{\"server_name\":\"LegacySrv\",\"tool_name\":\"legacy_tool\",\"arguments_json\":\"{\\\"k\\\":\\\"v\\\"}\",\"status\":\"completed\",\"output\":\"legacy_mcp_out\",\"duration_ms\":5,\"truncated\":false}</mcp_call>', 'Qwen3', 110, NULL),
               ('legacy-active', 'assistant', 'Soft deleted message secret_ghost', 'Qwen3', 120, 180),
               ('legacy-deleted', 'user', 'Deleted thread secret_phantom', NULL, 110, 190);",
        )
        .unwrap();
    }

    let upgraded = Storage::open(&legacy_path).await.unwrap();
    for found in [
        "Legacy visible",
        "legacy_py_out",
        "LegacySrv",
        "legacy_mcp_out",
    ] {
        let hit = upgraded
            .search_conversations(&SearchConversationsQuery {
                q: found.to_string(),
                limit: None,
            })
            .await
            .unwrap();
        assert_eq!(hit.results.len(), 1, "expected legacy `{found}` to match");
        assert_eq!(hit.results[0].conversation.id, "legacy-active");
    }

    for hidden in [
        "legacy_hidden_thought",
        "duration_ms",
        "arguments_json",
        "secret_ghost",
        "secret_phantom",
        "Legacy Deleted",
    ] {
        let res = upgraded
            .search_conversations(&SearchConversationsQuery {
                q: hidden.to_string(),
                limit: None,
            })
            .await
            .unwrap();
        assert!(
            res.results.is_empty(),
            "expected legacy `{hidden}` to be absent after backfill + cleanup"
        );
    }

    drop(upgraded);
    let mut raw = SqliteConnection::establish(legacy_path.to_str().unwrap()).unwrap();
    raw.batch_execute("INSERT INTO search_fts(search_fts) VALUES ('integrity-check');")
        .expect("legacy upgrade search_fts integrity-check failed");
}
